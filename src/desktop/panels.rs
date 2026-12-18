use super::*;
use super::{
    actions::entries,
    settings::{PROVIDERS, brand, language, language_matches, norm},
    view::{clock, column, heading, row},
};
use gpui_kit::component::text::TextView;

fn aggregate(rows: &[&Value]) -> (Value, u64, usize) {
    let (mut audio, mut usage, mut missing, mut ms, mut count) = (0., 0., 0, 0, 0);
    let mut tasks = vec![];
    let mut partial = false;
    for m in rows {
        let c = &m["costs"];
        if !c.is_object() {
            continue;
        }
        count += 1;
        ms += m["duration"].as_u64().unwrap_or_default();
        audio += c["audio_usd"].as_f64().unwrap_or_default();
        usage += c["llm_usd"].as_f64().unwrap_or_default();
        missing += c["missing"].as_u64().unwrap_or_default() + u64::from(c["audio_usd"].is_null());
        partial |= c["partial_audio"] == true;
        tasks.extend(c["tasks"].as_array().into_iter().flatten());
    }
    (
        json!({"audio_usd":audio,"llm_usd":usage,"missing":missing,"partial_audio":partial,"tasks":tasks}),
        ms,
        count,
    )
}

fn name(p: Page) -> &'static str {
    t(match p {
        Page::Notes => "My notes",
        Page::Ask => "Questions",
        Page::Topics => "Topics",
        Page::Models => "Models and account",
        Page::Audio => "Audio",
        Page::Prompts => "Prompts",
        Page::Costs => "Costs and response times",
        Page::Keys => "API keys",
        Page::Language => "Languages and vocabulary",
        Page::History => "Hint history",
        Page::Speaker => "Who said this?",
        Page::Review => "Quality review",
        Page::Locale => "Interface language",
        Page::Update => "Updates",
        Page::Tools => "Test Teams",
        _ => "Minuta",
    })
}
fn profile(id: &str) -> &'static str {
    t(match id {
        "personal" => "Personal",
        "work" => "Work",
        _ => "Choose an account",
    })
}
impl Desktop {
    fn drop_control(
        &self,
        key: &str,
        label: &str,
        enabled: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let c = self.colors();
        self.control(key.to_owned(), label.to_owned(), false, enabled, cx)
            .h(px(38.))
            .w_full()
            .border_1()
            .border_color(rgb(c.line))
            .bg(rgb(if self.prefs.light { 0xf6f9ff } else { 0x0b152a }))
            .text_color(rgb(c.text))
            .font_weight(FontWeight::NORMAL)
            .child(div().truncate().flex_1().child(label.to_owned()))
            .child("⌄")
            .into_any_element()
    }
    fn menu(
        &self,
        key: &str,
        current: &str,
        options: Vec<(&str, String)>,
        cx: &Context<Self>,
    ) -> Div {
        let open = self.ui.menu == key;
        let label = options
            .iter()
            .find(|(k, _)| *k == current)
            .map_or(current, |o| o.1.as_str());
        let enabled =
            !matches!(key, "profile" | "speech" | "delay" | "key-account") || !self.recording;
        let mut group = column()
            .gap(px(2.))
            .flex_shrink_0()
            .child(self.drop_control(&format!("menu/{key}"), label, enabled, cx));
        if open {
            for (k, v) in options {
                group = group.child(
                    self.button(format!("{key}/{k}"), v, false, cx)
                        .justify_start()
                        .when(current == k, |d| d.bg(rgb(self.colors().soft))),
                );
            }
        }
        group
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
            if keys { "key-account" } else { "profile" },
            if keys {
                &self.ui.key_profile
            } else {
                &self.prefs.account
            },
            choices,
            cx,
        )
    }
    fn audio(&self, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let mut d = column().gap(px(7.)).flex_shrink_0().child(self.small(t(
            "Select one or more devices. Minuta mixes each group into one channel.",
        )));
        for mic in [true, false] {
            d = d.child(
                row()
                    .justify_between()
                    .mt(px(8.))
                    .child(heading(
                        t(if mic {
                            "Microphones · Me"
                        } else {
                            "Computer audio · Others"
                        }),
                        c.muted,
                    ))
                    .when(mic, |d| {
                        d.child(self.button("refresh", t("Refresh"), false, cx))
                    }),
            );
            for (n, (key, title, _)) in self.devices.iter().enumerate().filter(|(_, r)| r.2 == mic)
            {
                d = d.child(self.check(
                    format!("device/{n}"),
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
        .child(self.button("apply-audio", t("Apply"), true, cx).h(px(40.)))
    }
    fn keys(&self, cx: &Context<Self>) -> Div {
        let mut d = column()
            .gap(px(10.))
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
                        .gap(px(6.))
                        .child(
                            self.control(
                                format!("save-key/{key}"),
                                t("Save"),
                                true,
                                !self.recording,
                                cx,
                            )
                            .child(t("Save")),
                        )
                        .when(status == "Windows", |r| {
                            r.child(
                                self.control(
                                    format!("remove-key/{key}"),
                                    t("Remove"),
                                    false,
                                    !self.recording,
                                    cx,
                                )
                                .child(t("Remove")),
                            )
                        }),
                );
        }
        d
    }
    fn models_panel(&self, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let p = &self.prefs;
        if !self.ui.picker.is_empty() {
            let mut d = column()
                .gap(px(7.))
                .flex_shrink_0()
                .child(
                    row()
                        .justify_between()
                        .child(self.button("picker/", t("Back"), false, cx))
                        .child(self.button("models", t("Refresh"), false, cx)),
                )
                .child(self.field(
                    "model_search",
                    t(if self.ui.picker == "browse" {
                        "Search provider models"
                    } else {
                        "Search or enter a model ID"
                    }),
                ));
            let mut services = row().flex_wrap().gap(px(3.)).child(self.button(
                "provider/all",
                t("All"),
                self.provider == "all",
                cx,
            ));
            for (key, label) in PROVIDERS {
                if !self.configured_services().any(|k| k == key) {
                    continue;
                }
                services = services.child(
                    self.button(format!("provider/{key}"), label, key == self.provider, cx)
                        .px(px(5.)),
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
                        self.button(format!("kind/{key}"), t(label), self.ui.filter == key, cx)
                            .px(px(4.)),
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
                    kind == "speech" && !self.recording && !self.working()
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
                    format!("{} · {kind}", brand(id))
                };
                d = d.child(
                    self.control(
                        format!("choose/{id}"),
                        id.to_owned(),
                        group == 0,
                        choose,
                        cx,
                    )
                    .h(px(54.))
                    .flex_col()
                    .items_start()
                    .gap(px(3.))
                    .child(div().w_full().truncate().child(if group == 0 {
                        format!("✓ {id}")
                    } else {
                        id.to_owned()
                    }))
                    .child(self.small(subtitle)),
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
                    "custom-model",
                    format!("{}{}", t("Use custom ID · "), raw.trim()),
                    false,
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
                d = d.child(self.button("panel/keys", t("Set API key"), false, cx));
            }
            return d;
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
            .gap(px(8.))
            .flex_shrink_0()
            .child(t("API account"))
            .child(self.account(false, cx))
            .child(t("Transcript"))
            .child(self.menu("speech", &speech, options, cx));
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
        d = d.child(self.button("picker/browse", t("Browse all provider models"), false, cx));
        if speech.starts_with("gpt-") && speech.contains("live") {
            d=d.child(t("Latency")).child(self.menu("delay",&self.get("delay",cx),[("minimal","Minimal"),("low","Low"),("medium","Medium"),("high","High · more context"),("xhigh","Highest")].map(|(k,v)|(k,t(v).into())).to_vec(),cx))
          .child(self.small(t("For multilingual meetings, start with medium latency. Higher latency gives the model more context before it displays text.")));
        }
        d = d.child(self.field("context", t("Meeting context")));
        if speech.starts_with("gpt-") || speech == "whisper" {
            d = d.child(self.toggle("adaptive", t("Detect quiet speech"), p.adaptive, cx));
        }
        d=d.child(self.toggle("teams",t("Speaker names from the Teams transcript"),p.teams,cx))
       .child(self.small(t("Open the transcript in Teams to match names to speech.")))
       .child(self.check("toggle/voices".into(),t("Local speaker detection · pyannote").into(),p.voices&&self.accounts["voices"]==true,!self.recording&&self.accounts["voices"]==true,cx))
       .child(self.small(t(if self.accounts["voices"]==true{"Numbers voices in computer audio after a few seconds. Teams names and manual edits take priority."}else{"Run pyannote.ps1 to install speaker detection, then restart Minuta."})))
       .child(self.check("pair".into(),t("One-on-one").into(),self.ui.pair,!self.recording,cx));
        if self.ui.pair {
            d = d.child(self.field("pair", t("Remote speaker")));
        }
        if speech.starts_with("gpt-") {
            d = d.child(self.toggle(
                "auto-repair",
                t("Repair transcript before generating notes"),
                p.auto_repair,
                cx,
            ));
        }
        d = d
            .child(heading(t("Meeting analysis"), c.muted).mt(px(12.)))
            .child(self.toggle(
                "analysis",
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
                            .mt(px(7.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t(title)),
                    )
                    .child(self.drop_control(&format!("picker/{id}"), &label, true, cx));
                if id == "memory_model" {
                    d=d.child(self.small(t("Analysis reads new turns before hints. Both models incur charges. On demand runs both manually.")));
                }
            }
        }
        if let Some(reason) = self.needs(cx) {
            d = d.child(self.small(reason));
        }
        d.child(self.button("panel/keys", t("Set up API keys"), true, cx))
    }
    fn terms(&self, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let mut d = column().gap(px(8.)).flex_shrink_0();
        let cfg = self.config(cx);
        for (key, label, mode) in [
            ("lang-mode", "Spoken languages", &self.prefs.lang_mode),
            ("term-mode", "Vocabulary", &self.prefs.term_mode),
        ] {
            d = d.child(heading(t(label), c.muted)).child(self.menu(
                key,
                mode,
                vec![
                    ("auto", t("Add automatically").into()),
                    ("suggest", t("Suggest").into()),
                    ("off", t("Manual only").into()),
                ],
                cx,
            ));
            if key == "lang-mode" {
                let mut tags = row().gap(px(4.)).flex_wrap();
                for (i, code) in cfg.languages.iter().enumerate() {
                    tags = tags.child(
                        self.button(
                            format!("lang-remove/{i}"),
                            format!("{}  ×", language(code)),
                            false,
                            cx,
                        )
                        .bg(rgb(c.soft))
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
                        "polish",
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
                            self.button(
                                format!("language-add/{id}"),
                                format!("{} · {id}", language(id)),
                                false,
                                cx,
                            )
                            .justify_start(),
                        );
                    }
                }
            } else {
                d = d.child(
                    row()
                        .gap(px(5.))
                        .child(div().min_w_0().flex_1().child(
                            Input::new(&self.fields["term_input"]).aria_label(t("Add terms")),
                        ))
                        .child(self.button("term-add", t("Add"), true, cx)),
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
                                .child(self.button(format!("term-remove/{i}"), "×", false, cx)),
                        );
                    }
                }
            }
        }
        for (i, (_, word)) in self.ui.learned.iter().enumerate() {
            d = d.child(self.button(
                format!("forget/{i}"),
                format!("{}{}{}", t("Added "), word, t(" · Undo")),
                false,
                cx,
            ));
        }
        for (i, word) in self.pending_terms(cx) {
            d = d.child(
                row()
                    .child(div().flex_1().child(word))
                    .child(self.button(format!("add/{i}"), t("Add"), false, cx))
                    .child(self.button(format!("ignore/{i}"), t("Skip"), false, cx)),
            );
        }
        d
    }
    fn prompts(&self, cx: &Context<Self>) -> Div {
        let mut d = column().gap(px(8.)).flex_shrink_0().child(self.toggle(
            "metrics",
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
                self.control(format!("prompt/{id}"), t(label), open, true, cx)
                    .h(px(58.))
                    .justify_start()
                    .child(if open { "⌄" } else { "›" })
                    .child(
                        column()
                            .flex_1()
                            .gap(px(3.))
                            .child(t(label))
                            .child(self.small(model).truncate()),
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
                                "hint-time"
                            } else {
                                "note-time"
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
                        "final",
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
                    .child(self.button(format!("reset/{key}"), t("Restore defaults"), false, cx));
                if id == "hint" {
                    d=d.child(self.toggle("use-qa",t("Use the latest question and answer in hints"),self.prefs.use_qa,cx))
               .child(self.toggle("listen",t("Suggest follow-ups while listening"),self.prefs.listen,cx))
               .child(self.small(t("Uses live captions during long turns. Additional hints can increase API costs.")));
                }
            }
        }
        d
    }

    fn topics_view(&self, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let mut d = column().gap(px(8.)).flex_shrink_0().child(self.button(
            "add-toggle",
            t("＋ Add topic"),
            false,
            cx,
        ));
        if self.ui.add_topic {
            d = d
                .child(self.field("topic", ""))
                .child(self.button("topic", t("Add"), true, cx));
        }
        if let Some(e) = &self.topic_error {
            d = d.child(self.small(e.clone()));
        }
        d = d.child(
            row()
                .justify_between()
                .child(heading(t("Meeting goal"), c.muted))
                .child(self.button(
                    "goal",
                    t(if self.ui.goal { "Done" } else { "Change" }),
                    false,
                    cx,
                )),
        );
        let goal = self.get("goal", cx);
        if self.ui.goal {
            d = d.child(self.field("goal", ""));
        } else if goal.is_empty() {
            d = d.child(
                self.small(
                    self.topics.memory["purpose"]
                        .as_str()
                        .filter(|v| !v.is_empty())
                        .unwrap_or(t("Follow the conversation"))
                        .to_owned(),
                ),
            );
        } else {
            d = d.child(goal);
        }
        use store::TopicStatus::*;
        for (group, label) in ["Open", "Later", "Covered"].into_iter().enumerate() {
            let rows = self
                .topics
                .topics
                .iter()
                .enumerate()
                .filter(|(_, t)| {
                    matches!((group, &t.status), (0, Open) | (1, Deferred) | (2, Covered))
                })
                .collect::<Vec<_>>();
            if group == 0 {
                d = d.child(heading(format!("{} · {}", t(label), rows.len()), c.muted));
            } else if !rows.is_empty() {
                d = d.child(self.button(
                    format!("group/{}", group - 1),
                    format!("{} · {}", t(label), rows.len()),
                    false,
                    cx,
                ));
                if !self.ui.expanded[group - 1] {
                    continue;
                }
            }
            for (n, item) in rows {
                let selected = self.ui.selected == Some(n);
                let header = self
                    .control(
                        format!("expand-topic/{n}"),
                        item.title.clone(),
                        selected,
                        true,
                        cx,
                    )
                    .h_auto()
                    .py(px(6.))
                    .flex_1()
                    .justify_start()
                    .child(if selected { "⌄" } else { "›" })
                    .child(div().flex_1().child(item.title.clone()));
                let mut bar = row().gap(px(2.)).child(header);
                if group == 0 {
                    for (key, label, glyph) in [("cover", "Covered", "✓"), ("later", "Later", "◷")]
                    {
                        bar = bar.child(
                            self.control(format!("{key}/{n}"), t(label), false, true, cx)
                                .p_0()
                                .size(px(24.))
                                .child(glyph),
                        );
                    }
                }
                let mut card = column()
                    .gap(px(6.))
                    .rounded(px(9.))
                    .bg(rgb(c.hint))
                    .child(bar);
                if selected {
                    for field in ["intent", "known"] {
                        if let Some(value) = item.fields.get(field).and_then(Value::as_str) {
                            card = card.child(self.small(value.to_owned()));
                        }
                    }
                    if !item.detail.is_empty() {
                        card = card.child(self.small(item.detail.clone()));
                    }
                    for gap in item
                        .fields
                        .get("gaps")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                    {
                        card = card.child(self.small(format!("• {gap}")));
                    }
                    let mut shown = vec![];
                    for row in ["question", "asked", "evidence"]
                        .into_iter()
                        .filter_map(|key| item.fields.get(key))
                        .flat_map(|v| {
                            v.as_array()
                                .map(Vec::as_slice)
                                .unwrap_or_else(|| std::slice::from_ref(v))
                        })
                    {
                        if shown.contains(&row) {
                            continue;
                        }
                        shown.push(row);
                        let quote = row["text"]
                            .as_str()
                            .or_else(|| row["quote"].as_str())
                            .unwrap_or_default();
                        if !quote.is_empty() && quote != item.quote {
                            card = card.child(self.small(quote.to_string()));
                        }
                    }
                    let mut controls = row().flex_wrap();
                    if !item.quote.is_empty() {
                        card = card.child(item.quote.clone());
                        controls = controls.child(self.button(
                            format!("evidence/{n}"),
                            tr("Evidence", "Dowody"),
                            false,
                            cx,
                        ));
                    }
                    if group > 0 {
                        controls = controls.child(self.button(
                            format!("reopen/{n}"),
                            t("Reopen"),
                            false,
                            cx,
                        ));
                    } else if self.recording && self.prefs.analysis {
                        controls = controls.child(self.button(
                            format!("bring/{n}"),
                            t("Bring back"),
                            false,
                            cx,
                        ));
                    }
                    card = card.child(controls.child(self.button(
                        format!("delete-topic/{n}"),
                        t("Remove"),
                        false,
                        cx,
                    )));
                }
                d = d.child(card);
            }
        }
        if self.ui.undo_topic.is_some() {
            d = d.child(self.button("undo-topic", t("Undo"), false, cx));
        }
        d = d.child(self.button(
            "refs",
            format!("{} · {}", t("Reference files"), self.ui.files.len()),
            false,
            cx,
        ));
        if self.ui.references {
            d=d.child(self.small(t("Choose UTF-8 TXT, MD or CSV files. Minuta searches them locally and sends relevant excerpts to the hint and question models during this meeting.")))
            .child(self.button("files-ref",t("＋ Add files"),false,cx));
            for (i, (name, _)) in self.ui.files.iter().enumerate() {
                d = d.child(
                    row()
                        .child(div().flex_1().child(name.clone()))
                        .child(self.button(format!("delete-ref/{i}"), t("Detach"), false, cx)),
                );
            }
        }
        d
    }
    pub(super) fn qa(&self, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let mut answers = column()
            .id("answers")
            .gap(px(10.))
            .overflow_y_scroll()
            .flex_1();
        let pending = self
            .ui
            .active_question
            .as_ref()
            .or(self.ui.queued_question.as_ref());
        if let Some(q) = pending {
            answers = answers.child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(q.text.clone()),
            );
            answers = answers.child(TextView::markdown(
                "pending",
                if self.processing != Some("ask") || self.output.is_empty() {
                    t("Preparing an answer…").to_string()
                } else {
                    self.output.clone()
                },
            ));
        }
        for (i, q) in self.ui.failed_questions.iter().enumerate().rev() {
            if self
                .questions
                .iter()
                .any(|saved| saved.request_id == q.request_id)
            {
                continue;
            }
            answers = answers.child(div().child(q.text.clone())).child(
                self.control(
                    format!("retry-failed/{i}"),
                    t("Retry"),
                    false,
                    self.can_ask(),
                    cx,
                )
                .child(t("Retry")),
            );
        }
        if self.questions.is_empty() && pending.is_none() && self.ui.failed_questions.is_empty() {
            answers = answers.child(self.small(t(if self.recording {
                "What would you like to ask? You can also paste a screenshot."
            } else {
                "No saved questions yet. Ask about this meeting."
            })));
        }
        for (i, q) in self.questions.iter().enumerate().rev() {
            if pending.is_some_and(|p| p.request_id == q.request_id) {
                continue;
            }
            let mut card = column()
                .flex_shrink_0()
                .gap(px(6.))
                .p(px(10.))
                .rounded(px(8.))
                .bg(rgb(c.rail));
            if let Some(reply) = q.reply_to.and_then(|n| self.questions.get(n)) {
                card = card.child(self.small(format!("↪ {}", reply.question)).truncate());
            }
            card = card
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(q.question.clone()),
                )
                .child(self.small(format!(
                    "{} · {} · {} {}",
                    q.at,
                    t(if q.after { "After the meeting" } else { "Live" }),
                    q.model,
                    if q.image { t("With image") } else { "" }
                )))
                .child(
                    row().flex_wrap().child(
                        self.button(
                            format!("include-q/{i}"),
                            if q.question_in_note {
                                t("Remove from notes")
                            } else {
                                t("Add question to notes")
                            },
                            q.question_in_note,
                            cx,
                        )
                        .h(px(25.)),
                    ),
                );
            if let Some(answer) = &q.answer {
                card = card
                    .child(TextView::markdown(("answer", i), answer.clone()))
                    .child(
                        row()
                            .flex_wrap()
                            .gap(px(4.))
                            .child(
                                self.button(format!("reply/{i}"), t("Reply"), false, cx)
                                    .h(px(25.)),
                            )
                            .child(
                                self.button(
                                    format!("include-a/{i}"),
                                    if q.in_note {
                                        t("Remove from notes")
                                    } else {
                                        t("Add to notes")
                                    },
                                    q.in_note,
                                    cx,
                                )
                                .h(px(25.)),
                            ),
                    );
            }
            if q.answer.is_none() && self.prefs.analysis {
                let failed = self
                    .ui
                    .failed_questions
                    .iter()
                    .position(|f| f.request_id == q.request_id);
                let label = t(if q.image && failed.is_none() {
                    "Retry with image"
                } else {
                    "Retry"
                });
                let action =
                    failed.map_or_else(|| format!("retry/{i}"), |n| format!("retry-failed/{n}"));
                card = card.child(self.small(t("No saved answer."))).child(
                    self.control(action, label, false, self.can_ask(), cx)
                        .child(label),
                );
            }
            answers = answers.child(card);
        }
        let mut d = column()
            .flex_1()
            .gap(px(6.))
            .child(answers)
            .on_drop(cx.listener(|v, drop: &ExternalPaths, _, cx| {
                if let Some(file) = drop.paths().first()
                    && let Err(e) = v.consume_file(file, "image")
                {
                    v.message = e;
                }
                cx.notify();
            }));
        if !self.prefs.analysis {
            return d.child(self.small(t("Analysis is off. Enable it in Models and account to ask questions via the API."))).child(self.button("panel/models",t("Models and account"),false,cx));
        }
        if !self.recording {
            d = d.child(
                row()
                    .flex_wrap()
                    .justify_between()
                    .child(t("Ask about this meeting"))
                    .child(self.button(
                        "panel/models",
                        format!(
                            "{} · {}",
                            profile(&self.prefs.account),
                            self.get("ask_model", cx)
                        ),
                        false,
                        cx,
                    )),
            );
        }
        if let Some(q) = self.reply.and_then(|i| self.questions.get(i)) {
            d = d.child(self.button("reply", format!("×  {}", q.question), false, cx));
        }
        if self.ui.show_prompt {
            d = d.child(self.field("ask_prompt", t("Answer instructions")));
        }
        let weak = cx.entity().downgrade();
        let editor = Textarea::new(&self.areas["question"])
            .h(px(65.))
            .aria_label(t("Question for the assistant"))
            .on_paste(move |item, _, cx| {
                let Some(image) = item.entries().iter().find_map(|e| {
                    if let ClipboardEntry::Image(img) = e {
                        Some(img.bytes.clone())
                    } else {
                        None
                    }
                }) else {
                    return false;
                };
                let weak = weak.clone();
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |v, cx| v.attach_image(&image, cx));
                });
                true
            });
        let image = self.ui.image.is_some();
        d.child(editor).child(
            row()
                .gap(px(3.))
                .flex_shrink_0()
                .child(
                    self.control(
                        if image { "clear-image" } else { "image" },
                        t(if image { "Remove image" } else { "Add image" }),
                        false,
                        true,
                        cx,
                    )
                    .when(!image, |d| d.child(icon_for_image()))
                    .when_some(self.ui.image.as_ref(), |d, data| {
                        d.child(
                            img(Arc::new(Image::from_bytes(ImageFormat::Jpeg, data.clone())))
                                .w(px(40.))
                                .h(px(28.)),
                        )
                        .child("×")
                    }),
                )
                .child(self.button(
                    "qa-prompt",
                    tr("Prompt", "Instrukcja"),
                    self.ui.show_prompt,
                    cx,
                ))
                .child(div().flex_1())
                .child(
                    self.control("ask", t("Ask"), false, self.can_ask(), cx)
                        .bg(rgb(self.primary()))
                        .text_color(rgb(self.ink()))
                        .child(t("Ask")),
                ),
        )
    }
    fn costs(&self, cx: &Context<Self>) -> Div {
        let mut d = column().gap(px(8.)).flex_shrink_0();
        let c = self.colors();
        if self.ui.bill {
            let data = &self.meter["costs"];
            d = d.child(heading(
                format!(
                    "{}{}{}",
                    t("This meeting · "),
                    clock(self.ms()),
                    t(" excluding pauses")
                ),
                c.muted,
            ));
            for (k, v) in super::meeting::values(data, self.ms()) {
                d = d.child(row().justify_between().child(k).child(v));
            }
            if data["missing"].as_u64().unwrap_or_default() > 0 {
                d = d.child(self.small(format!(
                    "{}{}{}",
                    t("No usage or rate data for "),
                    data["missing"],
                    t(" requests. They are excluded from the total.")
                )));
            }
            d = d.child(heading(t("Meeting analysis"), c.muted));
            if data["tasks"].as_array().is_none_or(Vec::is_empty) {
                d = d.child(self.small(t("No model responses.")));
            }
            for task in data["tasks"].as_array().into_iter().flatten() {
                let label = t(match task["mode"].as_str().unwrap_or_default() {
                    "memory" => "Conversation analysis",
                    "hint" => "Hints",
                    "summary" => "Live notes",
                    "final" => "Final summary",
                    "ask" => "Live questions",
                    _ => "Post-meeting questions",
                });
                d = d
                    .child(
                        row()
                            .justify_between()
                            .child(format!("{label} × {}", task["calls"]))
                            .child(format!(
                                "{:.5} USD",
                                task["usd"].as_f64().unwrap_or_default()
                            )),
                    )
                    .child(self.small(task["model"].as_str().unwrap_or_default().to_owned()));
                let timing = &task["timing"];
                if let Some(n) = timing["count"].as_f64().filter(|n| *n > 0.) {
                    d = d.child(self.small(format!(
                        "{} · {} · {}",
                        t("Wait"),
                        t("First text"),
                        t("Total")
                    )));
                    for (key, value, count) in
                        [("Last", &timing["last"], 1.), ("Average time", timing, n)]
                    {
                        let stats = ["wait_ms", "first_ms", "total_ms"].map(|k| {
                            let denom = if k == "wait_ms" && key == "Average time" {
                                timing["auto"].as_f64().unwrap_or_default()
                            } else {
                                count
                            };
                            value[k].as_f64().filter(|_| denom > 0.).map_or_else(
                                || "—".to_string(),
                                |x| format!("{:.2}s", x / denom / 1000.),
                            )
                        });
                        d = d.child(self.small(format!("{}   {}", t(key), stats.join(" · "))));
                    }
                    d = d.child(self.small(format!(
                        "{}{n}{}{:.2}s",
                        t("Samples: "),
                        t(" · Longest time to first text: "),
                        timing["max_first_ms"].as_f64().unwrap_or_default() / 1000.
                    )));
                }
                d = d.child(self.small(format!(
                    "{}{}{}{}{}{}{}{})",
                    t("Input tokens "),
                    task["input"],
                    t(" (including cached "),
                    task["cached"],
                    t(") · output "),
                    task["output"],
                    t(" (including reasoning "),
                    task["reasoning"]
                )));
            }
            d = d
                .child(heading(t("Transcript"), c.muted))
                .child(data["speech"].as_str().unwrap_or_default().to_owned());
            for (i, k) in ["Microphone", "Computer"].iter().enumerate() {
                d = d.child(self.small(format!(
                    "{} · {}",
                    t(k),
                    clock(data["audio_ms"][i].as_u64().unwrap_or_default())
                )));
                let r = &data["recognition"];
                if !r.is_null() {
                    d = d.child(self.small(format!(
                        "{}{}{}{}{}{}",
                        t(" · phrases sent "),
                        r["commits"][i],
                        t(" · empty results "),
                        r["empty"][i],
                        t(" · recovered from preview "),
                        r["recovered"][i]
                    )));
                }
            }
            for (i, s) in data["audio_segments"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                d = d.child(self.small(format!(
                    "{}{} · {} · {} USD",
                    t("Segment "),
                    i + 1,
                    s["model"],
                    s["usd"]
                )));
            }
            if data["repair_ms"].as_u64().unwrap_or_default() > 0 {
                d = d.child(self.small(format!(
                    "{}{} ms · {} USD",
                    t("Including repair · gpt-transcribe · "),
                    data["repair_ms"],
                    data["repair_usd"]
                )));
            }
        } else {
            let mut options = vec![("", t("All meetings").into())];
            for m in &self.spending {
                if let Some(month) = m["id"].as_str().and_then(|id| id.get(..6))
                    && !options.iter().any(|o| o.0 == month)
                {
                    options.push((month, format!("{}-{}", &month[..4], &month[4..])));
                }
            }
            d = d
                .child(t("Period"))
                .child(self.menu("period", &self.ui.period, options, cx));
            let rows = self
                .spending
                .iter()
                .filter(|m| {
                    m["id"]
                        .as_str()
                        .unwrap_or_default()
                        .starts_with(&self.ui.period)
                })
                .collect::<Vec<_>>();
            let (total, ms, count) = aggregate(&rows);
            if count > 0 {
                for (name, value) in super::meeting::values(&total, ms) {
                    d = d.child(row().justify_between().child(name).child(value));
                }
            }
            d = d.child(self.small(format!(
                "{}{count}{}{}{}",
                t("Priced meetings: "),
                t(" of "),
                rows.len(),
                t(". Older meetings without data are excluded.")
            )));
            if total["missing"] != 0 {
                d = d.child(self.small(t("The total excludes unpriced items.")));
            }
            for m in rows {
                let cost = &m["costs"];
                d = d
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .child(m["title"].as_str().unwrap_or_default().to_owned()),
                    )
                    .child(self.small(view::stamp(m["id"].as_str().unwrap_or_default())));
                if cost.is_null() {
                    d = d.child(self.small(t("No cost data")));
                    continue;
                }
                for (name, value) in
                    super::meeting::values(cost, m["duration"].as_u64().unwrap_or_default())
                {
                    d = d.child(
                        row()
                            .justify_between()
                            .child(self.small(name))
                            .child(self.small(value)),
                    );
                }
            }
            d = d.child(self.button("prices", tr("Update prices", "Odśwież ceny"), false, cx));
        }
        d.child(self.small(t("Estimates use the rates available at the time of each request. Discounts, taxes and free allowances are excluded. Microphone and computer audio are billed separately. Gemini transcription uses an average rate.")))
    }

    fn quality(&self, cx: &Context<Self>) -> Div {
        let mut d = column().gap(px(8.)).flex_shrink_0();
        let c = self.colors();
        let Some(rows) = self.review["rows"].as_array() else {
            return d.child(tr("Loading…", "Wczytywanie…"));
        };
        let mut filters = row().gap(px(6.)).flex_wrap();
        for (key, label, count) in [
            (
                "issues",
                "Needs review",
                self.review["issues"].as_u64().unwrap_or_default() as usize,
            ),
            (
                "unknown",
                "Uncertain speakers",
                self.review["unknown"].as_u64().unwrap_or_default() as usize,
            ),
            (
                "repaired",
                "Corrected",
                rows.iter().filter(|r| r["repaired"] == true).count(),
            ),
            ("all", "All", rows.len()),
        ] {
            filters = filters.child(self.button(
                format!("review-filter/{key}"),
                format!("{} · {count}", t(label)),
                self.ui.quality_filter == key,
                cx,
            ));
        }
        let idle = !self.working();
        let repair = self.review["issues"].as_u64().unwrap_or_default() > 0;
        d=d.child(filters).child(row().gap(px(8.)).flex_wrap()
        .child(self.control("repair-all",t("Fix automatically"),true,idle&&repair,cx).child(t("Fix automatically")))
        .child(self.control("undo",t("Undo change"),false,idle && self.review["undo"]==true,cx).child(t("Undo change")))
        .child(self.control("final",t("Regenerate notes"),false,idle && self.prefs.analysis && !self.transcript.trim().is_empty(),cx).child(t("Regenerate notes"))))
        .child(self.small(t("Audio repair sends selected clips to OpenAI gpt-transcribe. Text and speaker edits leave existing notes unchanged.")));
        let compare = &self.ui.comparison;
        d = d.child(
            row()
                .gap(px(6.))
                .flex_wrap()
                .child(self.button("import-teams", t("Compare with Teams"), false, cx))
                .when(!compare.source.is_empty(), |r| {
                    r.child(self.button("review-filter/teams", t("Teams comparison"), false, cx))
                })
                .when(!compare.matches.is_empty(), |r| {
                    r.child(self.button(
                        "apply-teams",
                        format!("{}{}", t("Fill in speakers · "), compare.matches.len()),
                        true,
                        cx,
                    ))
                }),
        );
        if self.ui.quality_filter == "teams" {
            for (i, (ms, person, text)) in compare.gaps.iter().enumerate() {
                d = d
                    .child(self.small(format!("{}  {person} · {text}", clock(*ms))))
                    .child(self.button(
                        format!("gap/{i}"),
                        tr("Insert turn", "Dodaj wypowiedź"),
                        false,
                        cx,
                    ));
            }
        }
        let mut found = false;
        for (i, r) in rows.iter().enumerate() {
            let id = r["id"].as_u64().unwrap_or_default() as usize;
            let team = compare.linked.get(&id);
            if match self.ui.quality_filter.as_str() {
                "teams" => team.is_none(),
                "issues" => r["issue"].is_null(),
                "unknown" => r["unknown"] != true,
                "repaired" => r["repaired"] != true,
                _ => false,
            } {
                continue;
            }
            found = true;
            let who = crate::i18n::current().speaker(r["speaker"].as_str().unwrap_or_default());
            let issue = match r["issue"].as_str() {
                Some("alfabet") => t("unexpected script"),
                Some("niepotwierdzone") => t("unconfirmed"),
                Some("brak tekstu") => t("missing text"),
                Some(_) => t("short result"),
                _ => "",
            };
            let mut card = column()
                .flex_shrink_0()
                .p(px(12.))
                .rounded(px(10.))
                .gap(px(6.))
                .bg(rgb(c.rail))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(format!(
                    "{} · {who}  {issue}",
                    clock(r["start"].as_u64().unwrap_or_default())
                )))
                .child(r["text"].as_str().unwrap_or_default().to_owned());
            if let Some((_, person, line)) = team {
                card = card.child(self.small(format!("Teams · {person} · {line}")));
            }
            if self.editing == Some(i) {
                if self.speaker_target.is_some() {
                    card = card.child(self.field("speaker", t("Speaker"))).child(
                        row()
                            .gap(px(5.))
                            .child(self.button("speaker", t("Save"), false, cx))
                            .child(self.button("unknown", t("Others"), false, cx)),
                    );
                }
                card = card.child(self.field("edit", t("Turn text"))).child(
                    row()
                        .gap(px(5.))
                        .child(self.button("text", t("Save"), true, cx))
                        .child(self.button("cancel-edit", t("Cancel"), false, cx)),
                );
            } else {
                card = card.child(
                    row()
                        .flex_wrap()
                        .child(self.button(format!("row/{i}"), t("Edit text"), false, cx))
                        .when(r["end"].as_u64() > r["start"].as_u64(), |d| {
                            d.child(self.button(
                                format!("transcribe/{i}"),
                                t("Transcribe again"),
                                false,
                                cx,
                            ))
                        }),
                );
            }
            d = d.child(card);
        }
        if !found {
            d = d.child(self.small(t("No turns in this view.")))
        }
        d
    }
    fn body(&self, p: Page, cx: &Context<Self>) -> Div {
        let mut d = column().gap(px(9.)).flex_shrink_0();
        match p {
            Page::Audio => self.audio(cx),
            Page::Language => self.terms(cx),
            Page::Models => self.models_panel(cx),
            Page::Prompts => self.prompts(cx),
            Page::Costs => self.costs(cx),
            Page::Topics => self.topics_view(cx),
            Page::Keys => self.keys(cx),
            Page::Review => self.quality(cx),
            Page::Speaker => d
                .child(
                    self.speaker_target
                        .as_ref()
                        .map(|(_, s)| s.clone())
                        .unwrap_or_default(),
                )
                .child(self.field("speaker", t("Speaker")))
                .child(
                    row()
                        .justify_end()
                        .gap(px(6.))
                        .child(self.button("unknown", t("Others"), false, cx))
                        .child(self.button("close", t("Cancel"), false, cx))
                        .child(self.button("speaker", t("Save"), true, cx)),
                )
                .child(
                    self.button(
                        "channel",
                        t("Apply to all computer audio (1:1), keeping manual edits"),
                        false,
                        cx,
                    )
                    .h_auto()
                    .py(px(8.)),
                ),
            Page::Locale => d
                .child(self.small(tr(
                    "Your transcription languages will stay the same.",
                    "Języki transkrypcji pozostaną bez zmian.",
                )))
                .child(
                    row()
                        .gap(px(7.))
                        .child(self.button("locale/en", "English", !self.prefs.polish, cx))
                        .child(self.button("locale/pl", "Polski", self.prefs.polish, cx)),
                ),
            Page::History => {
                d = d.child(self.field("hint_filter", t("Search hints")));
                let query = norm(&self.get("hint_filter", cx));
                for (i, h) in self.hints.iter().enumerate() {
                    if !norm(&format!("{} {}", h.text, h.why)).contains(&query) {
                        continue;
                    }
                    if let Some(at) = self.topics.memory["history"]
                        .as_array()
                        .and_then(|rows| rows.iter().rev().find(|r| r["text"] == h.text))
                        .and_then(|r| r["at"].as_u64())
                    {
                        d = d.child(self.small(clock(at)));
                    }
                    d = d
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(h.text.clone()),
                        )
                        .child(self.small(h.why.clone()));
                    if self.recording {
                        d = d.child(
                            row()
                                .child(self.button(
                                    format!("pin/{i}"),
                                    tr("Pin", "Przypnij"),
                                    h.pinned,
                                    cx,
                                ))
                                .child(self.button(
                                    format!("hide/{i}"),
                                    if h.hidden {
                                        tr("Restore", "Przywróć")
                                    } else {
                                        tr("Dismiss", "Odrzuć")
                                    },
                                    false,
                                    cx,
                                )),
                        );
                    }
                }
                d
            }
            Page::Tools => {
                d=d.child(t("Local · USD 0")).child(self.small(t("Open the transcript in Teams and keep the meeting window visible. Compare these entries with the ones in Teams.")));
                if let Some(info) = &self.probe {
                    let (status, note) = match info["status"].as_str().unwrap_or_default() {
                        "starting" => (t("Checking Teams…"), t("")),
                        "no_window" => (
                            t("No visible Teams window"),
                            t("Open Teams for desktop and restore the meeting window."),
                        ),
                        "no_call" => (
                            t("Teams is visible, but no meeting was found"),
                            t("Check that the meeting window and Leave button are visible."),
                        ),
                        "no_panel" => (
                            t("Transcript panel not found"),
                            t("Choose “Show transcript” in the meeting window."),
                        ),
                        "empty" => (
                            t("Panel visible · no speech"),
                            t("Wait for the first words to appear in the panel."),
                        ),
                        "unrecognized" => (
                            t("Panel visible · no match"),
                            t(
                                "Could not identify a name and a turn. Check that both are visible in Teams.",
                            ),
                        ),
                        "active" => (t("Panel visible · latest speaker"), t("")),
                        "stale" => (
                            t("Panel visible · no new speech"),
                            t("Latest entries below. Waiting for new data."),
                        ),
                        "ambiguous" => (
                            t("Multiple panels open"),
                            t("Leave the transcript visible in just one meeting."),
                        ),
                        "error" => (
                            t("UI Automation read error"),
                            t("Check whether Teams is responding."),
                        ),
                        _ => (
                            t("UI Automation read error"),
                            t("Check whether Teams is responding."),
                        ),
                    };
                    let rows = info["rows"]
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or_default();
                    d = d
                        .child(div().font_weight(FontWeight::BOLD).child(status))
                        .child(self.small(format!(
                            "{}{}",
                            t("Visible windows · "),
                            info["windows"].as_u64().unwrap_or_default()
                        )));
                    if info["status"] == "active" {
                        if let Some(last) = rows.last() {
                            d = d.child(last["name"].as_str().unwrap_or_default().to_owned());
                        }
                    } else {
                        d = d.child(note)
                    }
                    let age = if rows.is_empty() {
                        String::new()
                    } else {
                        format!(
                            "{}{}{}",
                            t("Last change "),
                            info["age_ms"].as_u64().unwrap_or_default() / 1000,
                            t(" s ago · ")
                        )
                    };
                    d = d
                        .child(self.small(format!(
                            "{age}{}{}{}",
                            t("Read "),
                            info["read_ms"].as_u64().unwrap_or_default() / 1000,
                            t(" s ago")
                        )))
                        .child(heading(t("Recent entries"), self.colors().muted));
                    if rows.is_empty() {
                        d = d.child(self.small(t("Waiting for Teams data.")));
                    }
                    for r in rows.iter().rev() {
                        d = d
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(format!(
                                "{}  {}",
                                r["name"].as_str().unwrap_or_default(),
                                r["time"].as_str().unwrap_or_default()
                            )))
                            .child(r["text"].as_str().unwrap_or_default().to_owned());
                    }
                    d = d.child(self.field("phrase", t("Check speaker match")));
                    if !self.get("phrase", cx).trim().is_empty() {
                        d = d.child(
                            info["matched"]
                                .as_str()
                                .map(|name| format!("{}{name}", t("Match · ")))
                                .unwrap_or_else(|| t("No reliable match · Others").into()),
                        );
                    }
                }
                d.child(self.button("close", t("End test"), true, cx))
            }
            Page::Update => {
                d = d.child(format!("Minuta {}", env!("CARGO_PKG_VERSION")));
                if let Some(version) = self.update["available"].as_str() {
                    d = d
                        .child(format!("{}{}", t("Available "), version))
                        .child(self.button("install", t("Update and restart"), true, cx));
                } else if let Some(error) = self.update["error"].as_str() {
                    d = d.child(error.to_string());
                } else {
                    d = d.child(t(
                        "You’re up to date. Minuta checks GitHub at startup and every 6 hours.",
                    ));
                }
                d.child(
                    row()
                        .gap(px(9.))
                        .child(self.button("check", t("Check again"), false, cx))
                        .child(self.button("releases", t("GitHub releases"), false, cx)),
                )
            }
            _ => d,
        }
    }
    pub(super) fn modal(
        &self,
        p: Page,
        width: f32,
        h: f32,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let c = self.colors();
        let size: f32 = match p {
            Page::Review => 780.,
            Page::History | Page::Tools => 625.,
            _ => 460.,
        };
        let mut content = column()
            .w(px(size.min(width - 40.)))
            .max_h(px(h - 48.))
            .p(px(18.))
            .rounded(px(17.))
            .bg(rgb(c.panel))
            .border_1()
            .border_color(rgb(c.line))
            .child(
                row()
                    .flex_shrink_0()
                    .justify_between()
                    .mb(px(10.))
                    .child(
                        div()
                            .text_size(px(19.))
                            .font_weight(FontWeight::BOLD)
                            .child(name(p)),
                    )
                    .child(self.button("close", "×", false, cx)),
            );
        content = content.child(self.status(cx));
        content = content.child(
            column()
                .id("dialog-body")
                .overflow_y_scroll()
                .child(self.body(p, cx)),
        );
        row()
            .id("modal")
            .absolute()
            .inset_0()
            .bg(rgba(0x020815a0))
            .justify_center()
            .occlude()
            .child(content)
    }
    pub(super) fn dock(&self, height: f32, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let mut dock = column()
            .w(px(self.ui.width))
            .h_full()
            .flex_shrink_0()
            .bg(rgb(c.panel));
        let panels = self
            .ui
            .panels
            .iter()
            .copied()
            .filter(|p| self.ui.visible(*p))
            .collect::<Vec<_>>();
        for (index, p) in panels.iter().copied().enumerate() {
            let key = match p {
                Page::Ask => "qa",
                Page::Notes => "notes",
                Page::Audio => "audio",
                Page::Language => "terms",
                Page::Models => "models",
                Page::Keys => "keys",
                Page::Costs => {
                    if self.ui.bill {
                        "bill"
                    } else {
                        "costs"
                    }
                }
                Page::Topics => "topics",
                _ => "prompts",
            };
            let mut header = row()
                .flex_shrink_0()
                .h(px(44.))
                .border_b_1()
                .border_color(rgb(c.line))
                .mb(px(10.))
                .child(
                    div()
                        .flex_1()
                        .truncate()
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name(p)),
                );
            if p == Page::Prompts {
                let cadence = |field| match self.get(field, cx).parse::<u64>().unwrap_or_default() {
                    0 => tr("manual", "ręcznie").to_string(),
                    n if n.is_multiple_of(60) => format!("{} min", n / 60),
                    n => format!("{n} s"),
                };
                header = header.child(self.small(format!(
                    "{} / {}",
                    cadence("hint_seconds"),
                    cadence("summary_seconds")
                )));
            }
            if p == Page::Ask && self.ui.panels.len() == 2 {
                header = header.child(self.button(
                    "zoom",
                    if self.ui.zoom {
                        t("Show second panel")
                    } else {
                        t("Questions only")
                    },
                    false,
                    cx,
                ));
            }
            header = header.child(
                self.button(format!("panel/{key}"), "×", false, cx)
                    .text_size(px(17.))
                    .text_color(rgb(c.muted)),
            );
            let mut section = column().px(px(14.)).pb(px(10.)).child(header);
            if p == Page::Ask {
                section = section.child(self.qa(cx));
            } else if p == Page::Notes {
                section = section
                    .child(
                        Textarea::new(&self.areas["manual"])
                            .flex_1()
                            .min_h_0()
                            .aria_label(t("My notes")),
                    )
                    .child(self.chosen());
            } else {
                section = section.child(
                    column()
                        .id(SharedString::from(format!("body-{p:?}")))
                        .flex_1()
                        .overflow_y_scroll()
                        .child(self.body(p, cx)),
                );
            }
            if index == 0 && panels.len() == 2 {
                dock = dock
                    .child(
                        section
                            .h(px(164. + (height - 336.).max(0.) * self.ui.tool_share))
                            .flex_shrink_0(),
                    )
                    .child(self.divider(Split::Tools, height - 336., cx));
            } else {
                dock = dock.child(section.flex_1());
            }
        }
        dock
    }
}
fn icon_for_image() -> Div {
    div().text_size(px(19.)).child("＋")
}
