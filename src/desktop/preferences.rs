use super::actions::entries;
use super::settings::{PROVIDERS, brand, language, language_matches, norm};
use super::view::{column, heading, left_row, row};
use super::*;
impl Desktop {
    pub(super) fn menu(
        &self,
        choice: impl Fn(String) -> A,
        current: &str,
        options: Vec<(&str, String)>,
        cx: &Context<Self>,
    ) -> Div {
        let key = format!("{:?}", choice(String::new()));
        let enabled = match choice(String::new()) {
            A::Delay(_) => self.delay_enabled(cx),
            A::AgentSearch(_) | A::AgentAudio(_) => self.idle(),
            A::AstraAfterStop(_) | A::AstraNotes(_) => {
                self.idle() && !self.prefs.account.is_empty()
            }
            A::MeetingMode(_) => self.idle() && !self.session.private_meeting,
            A::Profile(_) | A::Speech(_) | A::KeyAccount(_) => self.idle(),
            _ => true,
        };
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
    pub(super) fn keys(&self, cx: &Context<Self>) -> Div {
        let mut d = column()
            .gap_2p5()
            .flex_shrink_0()
            .child(self.account(true, cx))
            .child(self.chat_account(cx))
            .child(heading(t("API keys"), cx.theme().colors.muted_foreground).mt_2());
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
            let name = if group == 100 {
                t("Provider snapshots")
            } else if group < 2 {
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
            let subtitle =
                if self.uses_plan() && kind == "analysis" && crate::notes::provider(id) == "openai"
                {
                    t("ChatGPT plan").into()
                } else if let Some(rate) = self.prices["audio"][id]["rate"].as_f64() {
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
            d = d.child(self.small(t("Choose an account")));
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
            d = d.child(self.button(A::Panel(Page::Keys), t("Accounts"), cx));
        }

        d
    }
    pub(super) fn astra_backend(&self) -> Option<crate::quality::AstraBackend> {
        use crate::quality::AstraBackend;
        if self.mode() != Mode::Custom {
            return None;
        }
        if self.prefs.astra_rolling.contains(&self.prefs.account) {
            Some(AstraBackend::Rolling)
        } else if self.prefs.astra_codex.contains(&self.prefs.account) {
            Some(AstraBackend::Codex)
        } else if self.prefs.astra_after_stop.get(&self.prefs.account) == Some(&true) {
            Some(AstraBackend::Api)
        } else {
            None
        }
    }

    pub(super) fn astra_key(&self) -> bool {
        self.accounts[&self.prefs.account][0]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    }

    pub(super) fn auto_audio_repair(&self) -> bool {
        self.mode() == Mode::Custom
            && self.prefs.auto_repair
            && self.astra_backend() != Some(crate::quality::AstraBackend::Rolling)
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
            (
                crate::cohere::ID,
                tr(
                    "Cohere Transcribe 2 · local live preview",
                    "Cohere Transcribe 2 · lokalny podgląd na żywo",
                )
                .into(),
            ),
            ("whisper", t("Whisper · local, per phrase").into()),
        ];
        for (id, label) in &mut options {
            if !crate::cohere::local(id) {
                let origin = if self.models.get(*id) == Some(&"speech") {
                    t("Listed by provider")
                } else {
                    t("Built-in")
                };
                *label = format!("{label} · {origin}");
            }
        }
        if !options.iter().any(|o| o.0 == speech) {
            options.insert(0, (&speech, format!("{} · {speech}", t("Saved selection"))));
        }
        let mut d = column()
            .gap_2()
            .flex_shrink_0()
            .child(t("Profile"))
            .child(self.account(false, cx))
            .child(self.button(
                A::Panel(Page::Keys),
                if self.uses_plan() {
                    t("ChatGPT plan · Accounts")
                } else {
                    t("ChatGPT and API keys")
                },
                cx,
            ))
            .child(self.profile_options(cx))
            .when(self.mode() == Mode::Custom, |d| {
                d.child(t("Transcript"))
                    .child(self.menu(A::Speech, &speech, options, cx))
            });
        if speech == crate::cohere::ID && self.accounts["cohere"] == false {
            d = d.child(self.small(tr(
                "Install local transcription with cohere.ps1, then refresh devices.",
                "Zainstaluj lokalną transkrypcję przez cohere.ps1 i odśwież urządzenia.",
            )));
        }
        if self.recording {
            d=d.child(self.small(t("Transcript model locked until Stop. Analysis models and effort apply on the next request.")));
            d = d.child(
                self.small(if speech.starts_with("gpt-") && speech.contains("-live") {
                    t("Live latency changes apply at the next pause.")
                } else {
                    t("Live latency is unavailable for this transcription model.")
                }),
            );
        }
        if self.analysis_enabled() {
            d = d
            .child(t("Topics & Hints cadence"))
            .child(self.menu(
                A::Cadence,
                &self.prefs.cadence,
                vec![
                    ("fast", t("Fast").into()),
                    ("balanced", t("Balanced").into()),
                    ("economy", t("Economy").into()),
                ],
                cx,
            ))
            .child(self.small(if self.mode()==Mode::Device {
                tr("While listening, group updates every 8, 16 or 32 seconds. Questions and your own speech take priority.","W trybie słuchania łącz aktualizacje co 8, 16 lub 32 sekundy. Pytania i własna mowa mają priorytet.")
            } else { t("Fast analyzes completed turns immediately.") }))
            .child(t("Compact OpenAI context at"))
            .child(self.menu(A::CompactAt, &self.prefs.compact_at.to_string(),
                ["32000","64000","96000","128000","192000","272000"].into_iter()
                    .map(|n|(n,format!("{}k {}",&n[..n.len()-3],t("tokens")))).collect(),cx))
            .child(self.small(t("After this many input tokens, the next update starts from the meeting board and recent speech.")));
        }
        if !crate::cohere::local(&speech) {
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
            if !(self.uses_plan() && brand(&speech) == "OpenAI")
                && self.models.keys().any(|id| brand(id) == brand(&speech))
            {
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
        if self.mode() == Mode::Custom {
            d = d.child(self.button(A::Picker("browse"), t("Browse all provider models"), cx));
        }
        if speech.starts_with("gpt-") && speech.contains("-live") {
            d=d.child(t("Latency")).child(self.menu(A::Delay,&self.get("delay",cx),[("minimal","Minimal"),("low","Low"),("medium","Medium"),("high","High · more context"),("xhigh","Highest")].map(|(k,v)|(k,t(v).into())).to_vec(),cx))
          .child(self.small(t("Minimal displays captions sooner. Higher latency gives the model more context.")));
        }
        d = d.child(self.field("context", t("Meeting context")));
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
            .when(!self.private_meeting(),|d|d.child(self.toggle(Flag::VoiceCommands,t("Voice commands when muted in Teams"),p.voice_commands,cx)))
            .child(self.toggle(Flag::Teams, t("Speaker names from the Teams transcript"), p.teams, cx))
            .child(self.small(t("Open the transcript in Teams to match names to speech.")))
            .child(self.check(
                A::Toggle(Flag::Voices),
                t(if self.accounts["nemotron"]==true {"Local speakers · Nemotron 3 + WhisperX"} else if installed {"Local speaker detection · pyannote"} else {"Local speaker detection"}).into(),
                p.voices && installed,
                !self.recording && installed,
                cx,
            ))
            .child(self.small(if self.accounts["nemotron"]==true && matches!(self.mode(),Mode::Device|Mode::Private) {
                tr("Keep live speaker labels at Stop. Refine them later in Quality.","Po zatrzymaniu zachowaj oznaczenia mówców na żywo. Możesz je dopracować w zakładce Jakość.")
            } else {t(if self.accounts["nemotron"]==true {
                "Labels computer audio live and separates speakers within each turn after Stop. Teams names and manual edits take priority."
            } else if installed {
                "Numbers voices in computer audio after a few seconds. Teams names and manual edits take priority."
            } else {
                "Run speakers.ps1 to install local speaker detection, then restart Minuta."
            })}))
            .child(self.check(A::Pair, t("One-on-one").into(), self.ui.pair, self.idle(), cx));
        if self.ui.pair {
            d = d.child(self.field("pair", t("Remote speaker")));
        }
        if self.private_meeting() {
            return d;
        }
        if self.astra_notes(cx) {
            let mode = self.draft_mode();
            d=d.child(tr("Astra meeting notes","Notatki ze spotkania z Astrą"))
                .child(self.menu(A::AstraNotes,mode,vec![
                    ("after",tr("After Stop","Po zatrzymaniu").into()),
                    ("session",tr("Astra Live · one session","Astra Live · jedna sesja").into()),
                    ("agent",tr("Astra Agent · Experimental","Astra Agent · eksperymentalny").into()),
                    ("live",tr("Live drafts · text","Szkice na żywo · tekst").into()),
                    ("audio",tr("Live drafts + audio via Codex","Szkice na żywo + audio przez Codex").into())
                ],cx))
                .child(self.small(match mode {
                    "session"=>tr("Codex sends speech clips to OpenAI using its ChatGPT login. One Astra thread corrects captions and updates hints, topics and the meeting note as you speak. Stop saves the last update.","Codex wysyła fragmenty mowy do OpenAI przez swoje konto ChatGPT. W jednej sesji Astra poprawia napisy i aktualizuje podpowiedzi, tematy i notatkę. Stop zapisuje ostatnią aktualizację."),
                    "agent"=>tr("One Codex thread follows the meeting, can read a folder you choose and updates hints, topics and the note. After Stop you can continue it in Codex Desktop.","Jeden wątek Codex śledzi spotkanie, może czytać wybrany folder i aktualizuje podpowiedzi, tematy i notatkę. Po zatrzymaniu możesz kontynuować go w Codex Desktop."),
                    "after"=>tr("Astra writes the note after Stop. Speaker labels can finish in parallel.","Astra przygotuje notatkę po zatrzymaniu. Mówcy mogą być rozpoznawani równolegle."),
                    "audio"=>tr("Every 20 seconds, Codex sends settled recordings to OpenAI using its ChatGPT login. Astra drafts from text every 4 minutes using the notes account.","Co 20 sekund Codex wysyła zakończone wypowiedzi do OpenAI przez swoje konto ChatGPT. Co 4 minuty Astra tworzy szkic z tekstu przez konto notatek."),
                    _=>tr("Astra updates the draft from text every 4 minutes. Extra requests use your notes plan or API key. Speaker labels can finish after the note.","Co 4 minuty Astra aktualizuje szkic z tekstu. Dodatkowe zapytania korzystają z planu lub klucza API dla notatek. Oznaczenia mówców mogą być gotowe później.")
                }));
            if mode == "agent" {
                d = d.child(self.agent_settings(cx));
            }
            if mode == "session" {
                d = d
                    .child(self.toggle(
                        Flag::AstraDelta,
                        t("Update only what changed (experimental)"),
                        self.delta_live(),
                        cx,
                    ))
                    .child(self.small(t(
                        "Astra edits individual captions, topics, hints and note sections. When off, each update rewrites the whole note.",
                    )));
            }
        }
        if self.mode() == Mode::Custom {
            use crate::quality::AstraBackend;
            let current = match self.astra_backend() {
                Some(AstraBackend::Rolling) => "rolling",
                Some(AstraBackend::Codex) => "codex",
                Some(AstraBackend::Api) => "api",
                None => "off",
            };
            let mut sources = vec![
                ("off", tr("Off", "Wyłączona").into()),
                (
                    "codex",
                    tr(
                        "After Stop · ChatGPT via Codex",
                        "Po zatrzymaniu · ChatGPT przez Codex",
                    )
                    .into(),
                ),
            ];
            if speech == "gpt-live-transcribe" || current == "rolling" {
                sources.push((
                    "rolling",
                    tr(
                        "Live + after Stop · ChatGPT via Codex",
                        "Na żywo i po zatrzymaniu · ChatGPT przez Codex",
                    )
                    .into(),
                ));
            }
            if self.astra_key() || current == "api" {
                sources.push((
                    "api",
                    tr(
                        "After Stop · OpenAI API key",
                        "Po zatrzymaniu · Klucz API OpenAI",
                    )
                    .into(),
                ));
            }
            d=d.child(tr("Astra transcription","Transkrypcja Astrą"))
            .child(self.menu(A::AstraAfterStop,current,sources,cx))
            .child(self.small(match current {
                "rolling" if speech != "gpt-live-transcribe" => tr("Live corrections require GPT Live. Codex will check the recording after Stop only. Automatic paid audio repair stays off.",
                    "Korekty na żywo wymagają GPT Live. Codex sprawdzi nagranie po zatrzymaniu. Płatna automatyczna naprawa pozostaje wyłączona."),
                "rolling"=>tr("Every 20 seconds, Codex sends completed speech to OpenAI using its ChatGPT login. Live captions, speakers and hints keep running. This replaces automatic paid audio repair.",
                    "Co 20 sekund Codex wysyła zakończone wypowiedzi do OpenAI przez konto ChatGPT. Napisy, rozpoznawanie rozmówców i podpowiedzi działają na bieżąco. Ten tryb zastępuje płatną automatyczną naprawę."),
                "codex"=>tr("Sends speech to OpenAI using the ChatGPT account signed in to Codex on this PC. If unavailable, standard processing continues.",
                   "Wysyła mowę do OpenAI przez konto ChatGPT zalogowane w Codex na tym komputerze. Gdy Codex jest niedostępny, Minuta kontynuuje standardowe przetwarzanie."),
                "api" if !self.astra_key()=>tr("Add an OpenAI API key to this profile.","Dodaj klucz API OpenAI do tego profilu."),
                "api"=>tr("Sends recorded speech to OpenAI using this profile’s paid API key.","Wysyła nagraną mowę do OpenAI przez płatne API tego profilu."),
                _=>tr("Optional second pass. Live captions stay unchanged.","Opcjonalna druga transkrypcja. Napisy na żywo działają bez zmian."),
            }));
            if speech.starts_with("gpt-") && current != "rolling" {
                d = d.child(self.toggle(
                Flag::AutoRepair,
                t("Check and repair the transcript"),
                p.auto_repair,
                cx,
            )).child(self.small(t("Selected audio goes to gpt-transcribe during and after recording. Automatic analysis also proofreads the transcript. Additional usage applies.")));
            }
        }
        d = d
            .child(heading(t("Meeting analysis"), c.muted_foreground).mt_3())
            .child(self.toggle(
                Flag::Analysis,
                t("Hints, questions and summaries"),
                self.analysis_enabled(),
                cx,
            ));
        if self.analysis_enabled() {
            for (id, title) in [
                ("memory_model", "Live analysis · Topics and Hints"),
                ("ask_model", "Questions during and after meetings"),
                ("final_model", "Final note"),
            ] {
                if id == "memory_model" && self.agent_mode(cx) {
                    d = d.child(self.small(tr(
                        "Topics and hints · Astra Agent via Codex",
                        "Tematy i podpowiedzi · Astra Agent przez Codex",
                    )));
                    continue;
                }
                if id == "memory_model" && self.astra_notes(cx) && self.draft_mode() == "session" {
                    d = d.child(self.small(tr(
                        "Topics and hints · Astra Live via Codex",
                        "Tematy i podpowiedzi · Astra Live przez Codex",
                    )));
                    continue;
                }
                let value = self.get(id, cx);
                let label = if value.is_empty() {
                    t("Choose a model").to_owned()
                } else {
                    format!(
                        "{} · {value}",
                        if self.uses_plan() && brand(&value) == "OpenAI" {
                            t("ChatGPT plan")
                        } else {
                            brand(&value)
                        }
                    )
                };
                let mut header = row().mt_2().justify_between().child(
                    div()
                        .flex_1()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t(title)),
                );
                let mut controls = row().gap_2().child(
                    div().flex_1().min_w_0().child(
                        self.control(A::Picker(id), label.clone(), false, true, cx)
                            .w_full()
                            .dropdown_caret(true)
                            .child(div().min_w_0().truncate().child(label)),
                    ),
                );
                let levels = crate::notes::effort::levels(&value);
                if !levels.is_empty() {
                    let mode = id.trim_end_matches("_model");
                    let name = |level: &str| match level {
                        "none" => t("None"),
                        "minimal" => t("Minimal"),
                        "low" => t("Low"),
                        "medium" => t("Medium"),
                        "high" => t("High"),
                        "xhigh" => t("Very high"),
                        "max" => t("Maximum"),
                        _ => t("Default"),
                    };
                    let auto = crate::notes::effort::automatic(&value, mode);
                    let mut options = vec![(
                        "auto",
                        auto.map_or_else(
                            || t("Default").into(),
                            |v| format!("{} · {}", t("Auto"), name(v)),
                        ),
                    )];
                    if auto.is_some() {
                        options.push(("default", t("Default").into()));
                    }
                    options.extend(levels.iter().map(|&v| (v, name(v).to_owned())));
                    let selected = self.prefs.effort(id, &value);
                    let current = if options.iter().any(|(k, _)| *k == selected) {
                        selected
                    } else {
                        "auto"
                    };
                    header = header.child(self.small(t("Effort")));
                    controls = controls.child(div().w(px(144.)).child(self.menu(
                        |level| A::Effort(id, level),
                        current,
                        options,
                        cx,
                    )));
                }
                d = d.child(header).child(controls);
                if id == "memory_model" {
                    d=d.child(self.small(t("One request updates Topics, Hints and live notes. Edit their prompts in Prompts.")));
                }
            }
        }
        if let Some(reason) = self.needs(cx) {
            d = d.child(self.small(reason));
        }
        d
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
                let (total, added) = self.vocabulary_count(cx);
                d = d.child(self.small(format!(
                    "{} {total} · {} {added}",
                    t("Vocabulary entries"),
                    t("Added this session")
                )));
                let query = norm(&self.get("term_filter", cx));
                let words = entries(&self.get("words", cx));
                if !words.is_empty() {
                    d = d.child(self.field("term_filter", t("Search vocabulary")));
                    let mut filtered = words
                        .iter()
                        .enumerate()
                        .filter(|(_, s)| norm(s).contains(&query))
                        .collect::<Vec<_>>();
                    filtered.sort_by_cached_key(|(_, s)| (self.word_badge(s).is_none(), norm(s)));
                    if !query.is_empty() {
                        d = d.child(self.small(format!("{} / {}", filtered.len(), words.len())));
                    }
                    if words.len() > 1000 && cfg.model.starts_with("gemini") {
                        d=d.child(self.small(t("Gemini transcription uses the first 1,000 terms added. The remaining terms stay in your vocabulary.")));
                    }
                    for (i, word) in filtered {
                        d = d.child(
                            row()
                                .gap_1()
                                .child(div().min_w_0().flex_1().child(word.clone()))
                                .when_some(self.word_badge(word), |row, badge| {
                                    row.child(
                                        self.small(badge)
                                            .id(("term-badge", i))
                                            .test_support()
                                            .text_color(c.primary)
                                            .bg(c.secondary)
                                            .px_1p5()
                                            .rounded_md(),
                                    )
                                })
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
        let pending = self.pending_terms(cx);
        if !pending.is_empty() {
            d = d.child(heading(
                format!("{} · {}", t("Pending suggestions"), pending.len()),
                c.muted_foreground,
            ));
        }
        for (i, word) in pending {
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
            ("summary", "Topics and live notes"),
            ("final", "Final note"),
        ] {
            let open = self.ui.prompt.split_whitespace().any(|p| p == id);
            let task = if matches!(id, "summary" | "hint") {
                "memory"
            } else {
                id
            };
            let model = self.get(&format!("{task}_model"), cx);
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
                if matches!(id, "summary" | "hint") {
                    let (action, enabled): (fn(String) -> A, bool) = if id == "summary" {
                        (A::NoteTime, self.prefs.auto_notes)
                    } else {
                        (A::HintTime, self.prefs.automatic)
                    };
                    d = d.child(self.menu(
                        action,
                        if enabled { "1" } else { "0" },
                        vec![
                            ("1", tr("With new turns", "Po nowych wypowiedziach").into()),
                            ("0", t("On demand").into()),
                        ],
                        cx,
                    ));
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
                    d = d
                        .child(self.toggle(
                            Flag::UseQa,
                            t("Use the latest question and answer in hints"),
                            self.prefs.use_qa,
                            cx,
                        ))
                        .child(self.toggle(
                            Flag::Listen,
                            t("Suggest follow-ups while listening"),
                            self.prefs.listen,
                            cx,
                        ))
                        .child(self.small(t(
                            "Checks pending follow-ups and includes live captions with new turns.",
                        )));
                }
            }
        }
        d
    }
}
