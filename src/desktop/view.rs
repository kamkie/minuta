use super::*;
use gpui_kit::component::text::TextView;

#[derive(Clone, Copy)]
struct Colors {
    bg: u32,
    panel: u32,
    rail: u32,
    hint: u32,
    soft: u32,
    line: u32,
    text: u32,
    muted: u32,
    accent: u32,
    other: u32,
}
const DARK: Colors = Colors {
    bg: 0x080f1f,
    panel: 0x111e34,
    rail: 0x0b162a,
    hint: 0x0a3045,
    soft: 0x173550,
    line: 0x263953,
    text: 0xe7f0fc,
    muted: 0x99b3d2,
    accent: 0x5fe8ff,
    other: 0x47e8cc,
};
const LIGHT: Colors = Colors {
    bg: 0xf6f9ff,
    panel: 0xffffff,
    rail: 0xe8f1ff,
    hint: 0xe1f8fb,
    soft: 0xd6e8fe,
    line: 0xd7e3f4,
    text: 0x0c2244,
    muted: 0x506985,
    accent: 0x1556db,
    other: 0x007e78,
};

fn row() -> Div {
    div().flex().items_center()
}
fn column() -> Div {
    div().flex().flex_col().min_h_0().min_w_0()
}
fn icon(name: Glyph, size: f32) -> Icon {
    Icon::new(name).with_size(px(size))
}
fn heading(label: impl Into<SharedString>, color: u32) -> Div {
    div()
        .text_size(px(11.))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(color))
        .child(label.into())
}

fn waveform(peaks: impl Iterator<Item = f32>) -> Div {
    let mut wave = row().flex_1().min_w_0().justify_between();
    for (i, peak) in peaks.enumerate() {
        let mix = (i as f32 * 0.065).sin().powi(2);
        let tint = rgb(0x38b2ff).blend(rgb(0x5cffdb).opacity(mix));
        wave = wave.child(
            div()
                .rounded_full()
                .bg(tint)
                .w(relative(0.0058))
                .h(px(3. + peak * 32.)),
        );
    }

    wave
}
fn caption_row(
    i: usize,
    stamp: &str,
    name: &str,
    line: &str,
    preview: bool,
    selection: &TextSelectionHandle,
    c: Colors,
) -> AnyElement {
    let prefix = format!("{stamp}     ");
    let text = format!("{prefix}{name}   {line}");
    let color = if matches!(name, "Me" | "Ja") {
        c.accent
    } else {
        c.other
    };
    let run = SelectableText::with_handle(("caption", i), selection.clone(), text)
        .document_order(i as u64)
        .highlights([
            (
                0..stamp.len(),
                HighlightStyle {
                    color: Some(rgb(if preview { c.accent } else { c.muted }).into()),
                    ..Default::default()
                },
            ),
            (
                prefix.len()..prefix.len() + name.len(),
                HighlightStyle {
                    color: Some(rgb(color).into()),
                    font_weight: Some(FontWeight::BOLD),
                    ..Default::default()
                },
            ),
        ]);
    div()
        .w_full()
        .px(px(6.))
        .when(!preview, |d| d.pb(px(6.)))
        .line_height(px(23.))
        .when(preview, |d| {
            d.bg(rgb(c.soft))
                .border_l_2()
                .border_color(rgb(c.accent))
                .rounded(px(4.))
        })
        .child(run)
        .into_any_element()
}
pub(super) fn clock(ms: u64) -> String {
    let s = ms / 1000;
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

fn pages() -> [(Page, Glyph, &'static str); 12] {
    use Page::*;
    [
        (Setup, Glyph::Activity, tr("Meeting", "Spotkanie")),
        (Audio, Glyph::Mic, tr("Audio", "Dźwięk")),
        (Language, Glyph::BookOpen, tr("Vocabulary", "Słownik")),
        (Notes, Glyph::SquarePen, tr("Notes", "Notatki")),
        (
            Ask,
            Glyph::MessageCircleQuestionMark,
            tr("Questions", "Pytania"),
        ),
        (Hints, Glyph::Lightbulb, tr("Hints", "Podpowiedzi")),
        (Topics, Glyph::ListChecks, tr("Topics", "Tematy")),
        (Review, Glyph::ClipboardCheck, tr("Review", "Korekta")),
        (Models, Glyph::KeyRound, tr("Models", "Modele")),
        (Prompts, Glyph::Layers, tr("Prompts", "Instrukcje")),
        (Costs, Glyph::ChartColumn, tr("Usage", "Koszty")),
        (
            Tools,
            Glyph::SlidersHorizontal,
            tr("Settings", "Ustawienia"),
        ),
    ]
}

impl Desktop {
    fn colors(&self) -> Colors {
        if self.prefs.light { LIGHT } else { DARK }
    }
    fn button<I: Into<String>, L: Into<String>>(
        &self,
        id: I,
        label: L,
        active: bool,
        cx: &Context<Self>,
    ) -> impl StatefulInteractiveElement + ParentElement + Styled + IntoElement + use<I, L> {
        let id = id.into();
        let label = label.into();
        let c = self.colors();
        row()
            .id(SharedString::from(id.clone()))
            .role(Role::Button)
            .aria_label(label.clone())
            .test_support()
            .h(px(32.))
            .min_w_0()
            .flex_shrink_0()
            .justify_center()
            .px(px(10.))
            .gap(px(5.))
            .rounded(px(8.))
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .bg(rgb(if active { c.accent } else { c.soft }))
            .text_color(rgb(if active { c.bg } else { c.accent }))
            .cursor_pointer()
            .hover(|d| d.opacity(0.78))
            .on_click(cx.listener(move |v, _, w, cx| v.click(&id, w, cx)))
            .child(div().truncate().child(label))
    }
    fn toggle(
        &self,
        id: &str,
        label: &str,
        on: bool,
        cx: &Context<Self>,
    ) -> impl StatefulInteractiveElement + ParentElement + Styled + IntoElement + use<> {
        self.button(
            format!("toggle/{id}"),
            format!("{}  {label}", if on { "✓" } else { "○" }),
            on,
            cx,
        )
        .justify_start()
    }
    fn field(&self, id: &'static str, label: &'static str) -> Div {
        let mut d = column()
            .gap(px(5.))
            .flex_shrink_0()
            .child(heading(label, self.colors().muted));
        if let Some(editor) = self.areas.get(id) {
            d = d.child(Textarea::new(editor));
        } else {
            d = d.child(Input::new(&self.fields[id]).id(id).aria_label(label));
        }
        d
    }
    fn small(&self, s: impl Into<SharedString>) -> Div {
        div()
            .text_size(px(12.))
            .line_height(px(18.))
            .text_color(rgb(self.colors().muted))
            .child(s.into())
    }
    fn nav(&self, cx: &Context<Self>) -> impl IntoElement {
        let c = self.colors();
        let mut nav = column()
            .id("navigation")
            .overflow_y_scroll()
            .flex_shrink_0()
            .w(px(144.))
            .gap(px(3.))
            .pr(px(10.));
        for (page, glyph, title) in pages() {
            let active = self.page == page;
            nav = nav.child(
                row()
                    .id(SharedString::from(format!("tab-{page:?}")))
                    .role(Role::Button)
                    .aria_label(title)
                    .test_support()
                    .when(matches!(page, Page::Notes | Page::Models), |d| {
                        d.mt(px(11.))
                    })
                    .h(px(37.))
                    .flex_shrink_0()
                    .px(px(9.))
                    .gap(px(9.))
                    .rounded(px(9.))
                    .text_size(px(13.))
                    .text_color(rgb(if active { c.accent } else { c.muted }))
                    .when(active, |d| d.bg(rgb(c.soft)))
                    .hover(|d| d.bg(rgb(c.panel)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |v, _, w, cx| {
                        v.navigate(page, w, cx);
                        cx.notify();
                    }))
                    .child(icon(glyph, 16.))
                    .child(title),
            );
        }
        nav
    }
    fn library(&self, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let mut list = column()
            .id("library")
            .overflow_y_scroll()
            .gap(px(6.))
            .flex_1();
        let query = self.get("search", cx).to_lowercase();
        for m in &self.history {
            if !m.title.to_lowercase().contains(&query) && !m.id.contains(&query) {
                continue;
            }
            let id = m.id.clone();
            let active = self.id.as_ref() == Some(&m.id);
            let mut item = column()
                .id(SharedString::from(format!("open/{id}")))
                .role(Role::Button)
                .aria_label(m.title.clone())
                .test_support()
                .rounded(px(9.))
                .p(px(12.))
                .gap(px(4.))
                .flex_shrink_0()
                .bg(rgb(if active { c.soft } else { c.panel }))
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(m.title.clone()),
                )
                .child(self.small(format!(
                    "{}   ·   {}   ·   {}",
                    m.id.get(..8).unwrap_or_default(),
                    clock(m.duration),
                    m.language
                )));
            if !self.recording && self.busy.is_none() && self.processing.is_none() {
                item = item.cursor_pointer().hover(|d| d.bg(rgb(c.soft))).on_click(
                    cx.listener(move |v, _, w, cx| v.click(&format!("open/{id}"), w, cx)),
                );
            }
            list = list.child(item);
        }
        column()
            .flex_1()
            .gap(px(10.))
            .p(px(15.))
            .bg(rgb(c.rail))
            .child(
                row()
                    .justify_between()
                    .child(heading(tr("MEETINGS", "SPOTKANIA"), c.muted))
                    .child(self.button("refresh", tr("Refresh", "Odśwież"), false, cx)),
            )
            .child(self.field("search", tr("Search meetings", "Szukaj spotkań")))
            .when(self.history.is_empty(), |d| {
                d.child(self.small(tr(
                    "Your recordings will appear here.",
                    "Tu pojawią się Twoje nagrania.",
                )))
            })
            .child(list)
    }
    fn transcript(&self, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let mut bar = row()
            .justify_between()
            .child(heading(tr("TRANSCRIPT", "TRANSKRYPCJA"), c.muted));
        if self.recording && !self.list.is_following_tail() {
            bar = bar.child(self.button("follow", tr("Follow ↓", "Śledź ↓"), false, cx))
        } else {
            bar = bar.child(self.small(self.lines.len().to_string()))
        }
        let mut d = column()
            .flex_1()
            .p(px(15.))
            .gap(px(12.))
            .bg(rgb(c.panel))
            .child(bar);
        let lines = self.lines.clone();
        let sel = self.selection.clone();
        let lang = crate::i18n::current();
        if lines.is_empty() {
            d = d.child(
                column()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap(px(13.))
                    .text_color(rgb(c.muted))
                    .child(icon(Glyph::Activity, 32.))
                    .child(div().text_center().child(if self.recording {
                        tr("Listening for speech…", "Czekam na wypowiedź…")
                    } else {
                        tr("No transcript yet", "Brak transkrypcji")
                    })),
            );
        } else {
            let edit = self.recording && self.page == Page::Review;
            let entity = cx.entity().downgrade();
            d = d.child(
                list(self.list.clone(), move |i, _, _| {
                    let (stamp, speaker, line) = actions::split_line(&lines[i]);
                    let caption =
                        caption_row(i, stamp, lang.speaker(speaker), line, false, &sel, c);
                    let mut turn = column().child(caption);
                    if edit && speaker != "Ja" {
                        let entity = entity.clone();
                        turn = turn.child(
                            div()
                                .id(("edit", i))
                                .cursor_pointer()
                                .text_color(rgb(c.accent))
                                .text_size(px(12.))
                                .pb(px(10.))
                                .child(tr("Edit speaker", "Zmień mówcę"))
                                .on_click(move |_, w, cx| {
                                    let _ = entity
                                        .update(cx, |v, cx| v.click(&format!("edit/{i}"), w, cx));
                                }),
                        );
                    }
                    turn.into_any_element()
                })
                .flex_1()
                .min_h_0()
                .w_full(),
            );
        }
        if let Some(preview) = self.meter["preview"].as_str().filter(|s| !s.is_empty()) {
            d = d.child(
                div()
                    .p(px(10.))
                    .bg(rgb(c.hint))
                    .text_color(rgb(c.other))
                    .child(preview.to_owned()),
            );
        }
        d
    }
    fn deck(&self, cx: &Context<Self>) -> Div {
        let mut deck =
            row()
                .gap(px(12.))
                .px(px(15.))
                .h(px(63.))
                .flex_shrink_0()
                .rounded(px(14.))
                .text_color(rgb(0xffffff))
                .bg(linear_gradient(
                    110.,
                    linear_color_stop(rgb(0x0b2551), 0.),
                    linear_color_stop(rgb(0x0e4877), 1.),
                ))
                .child(div().size(px(8.)).rounded_full().bg(rgb(
                    if self.recording && !self.paused {
                        0xff61ba
                    } else {
                        0x47e8cc
                    },
                )))
                .child(self.busy.unwrap_or_else(|| {
                    if self.paused {
                        tr("Paused", "Pauza")
                    } else if self.recording {
                        tr("Recording", "Nagrywanie")
                    } else if self.id.is_some() {
                        tr("Saved", "Zapisano")
                    } else {
                        tr("Ready", "Gotowe")
                    }
                }))
                .child(
                    div()
                        .text_size(px(19.))
                        .font_family("Consolas")
                        .child(clock(self.ms())),
                )
                .child(waveform(self.peaks.iter().copied()));
        if self.recording {
            if self.busy.is_none() {
                deck = deck
                    .child(self.button(
                        "pause",
                        if self.paused {
                            tr("Resume", "Wznów")
                        } else {
                            tr("Pause", "Pauza")
                        },
                        false,
                        cx,
                    ))
                    .child(
                        self.button("stop", tr("Stop", "Zakończ"), true, cx)
                            .bg(rgb(0xff69bb))
                            .text_color(rgb(0x270016))
                            .px(px(19.))
                            .rounded_full(),
                    );
            }
        } else if self.busy.is_none() && self.processing.is_none() {
            deck = deck.child(
                self.button(
                    "start",
                    if self.id.is_some() {
                        tr("Resume recording", "Wznów nagrywanie")
                    } else {
                        tr("Start recording", "Rozpocznij nagrywanie")
                    },
                    true,
                    cx,
                )
                .px(px(16.))
                .rounded_full(),
            );
        }
        deck
    }
}
impl Render for Desktop {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors();
        let compact = w.viewport_size().width < px(970.);
        let header = row()
            .h(px(55.))
            .flex_shrink_0()
            .gap(px(9.))
            .child(
                div()
                    .text_color(rgb(c.accent))
                    .child(icon(Glyph::Activity, 22.)),
            )
            .child(
                div()
                    .text_size(px(19.))
                    .font_weight(FontWeight::BOLD)
                    .child("Minuta"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(c.muted))
                    .child(self.get("title", cx)),
            )
            .when(
                !self.recording && self.busy.is_none() && self.processing.is_none(),
                |d| {
                    d.child(self.button(
                        "sidebar",
                        if self.sidebar {
                            tr("Transcript", "Transkrypcja")
                        } else {
                            tr("Meetings", "Spotkania")
                        },
                        false,
                        cx,
                    ))
                    .child(self.button(
                        "new",
                        tr("+ New meeting", "+ Nowe spotkanie"),
                        false,
                        cx,
                    ))
                },
            )
            .child(
                self.button("folder", tr("Files", "Pliki"), false, cx)
                    .child(icon(Glyph::Folder, 15.)),
            )
            .child(
                self.button("toggle/theme", "", false, cx)
                    .child(icon(
                        if self.prefs.light {
                            Glyph::Moon
                        } else {
                            Glyph::Sun
                        },
                        16.,
                    ))
                    .aria_label(tr("Theme", "Motyw")),
            );
        let mut screen = column()
            .size_full()
            .bg(rgb(c.bg))
            .text_color(rgb(c.text))
            .font_family("Segoe UI")
            .text_size(px(14.))
            .px(px(14.))
            .pb(px(12.))
            .child(header)
            .child(self.deck(cx));
        if let Some(note) = self.meter["error"]
            .as_str()
            .filter(|_| self.recording)
            .or_else(|| (!self.message.is_empty()).then_some(self.message.as_str()))
        {
            screen = screen.child(
                row()
                    .mt(px(7.))
                    .gap(px(10.))
                    .px(px(8.))
                    .bg(rgb(c.soft))
                    .rounded(px(7.))
                    .child(div().flex_1().child(note.to_string()))
                    .child(self.button("dismiss", "×", false, cx)),
            );
        }
        screen.child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .mt(px(14.))
                .child(self.nav(cx))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .rounded(px(13.))
                        .overflow_hidden()
                        .bg(rgb(c.line))
                        .gap(px(1.))
                        .child(if self.sidebar {
                            self.library(cx)
                        } else {
                            self.transcript(cx)
                        })
                        .child(self.panel(compact, cx)),
                ),
        )
    }
}
impl Desktop {
    fn audio_info(&self, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let mut d = column()
            .gap(px(7.))
            .bg(rgb(c.hint))
            .rounded(px(9.))
            .p(px(12.))
            .flex_shrink_0();
        if self.page != Page::Audio {
            d = d.child(self.button(
                "audio",
                tr("Choose devices", "Wybierz urządzenia"),
                false,
                cx,
            ));
        }
        for (i, title) in [
            tr("Microphone", "Mikrofon"),
            tr("System audio", "Dźwięk systemu"),
        ]
        .into_iter()
        .enumerate()
        {
            let enabled = self
                .devices
                .iter()
                .any(|t| t.2 == (i == 0) && self.prefs.ids.contains(&t.0));
            let silent = self.recording
                && !self.paused
                && self.ms().saturating_sub(self.last_signal[i]) >= 5000;
            let status = if !enabled {
                tr("Off", "Wył.")
            } else if silent {
                tr("No signal", "Brak sygnału")
            } else {
                tr("On", "Wł.")
            };
            d = d
                .child(row().justify_between().child(title).child(heading(
                    status,
                    if enabled && silent { 0xfa9655 } else { c.other },
                )))
                .child(
                    div().h(px(4.)).rounded_full().bg(rgb(c.line)).child(
                        div()
                            .w(relative(self.level(i).sqrt()))
                            .h_full()
                            .bg(rgb(c.other)),
                    ),
                );
        }
        d = d.child(self.small(tr(
            "System audio includes all apps on the selected output.",
            "Dźwięk systemu obejmuje wszystkie aplikacje na wybranym wyjściu.",
        )));

        d
    }
    fn panel(&self, compact: bool, cx: &Context<Self>) -> impl IntoElement {
        let c = self.colors();
        let (_, glyph, label) = pages().into_iter().find(|p| p.0 == self.page).unwrap();
        let mut d = column().gap(px(10.)).p(px(15.)).flex_shrink_0().w_full();
        let b = |k: &str, l: &str, a| self.button(k.to_owned(), l.to_owned(), a, cx);
        let toggle = |k: &str, l: &str, a| self.toggle(k, l, a, cx);
        let save = || b("save", tr("Apply", "Zastosuj"), true);
        let languages = || {
            let mut r = row().gap(px(5.)).flex_wrap();
            for (id, label) in [
                ("pl", "Polski"),
                ("en", "English"),
                ("pl, en", "PL + EN"),
                ("", "Auto"),
            ] {
                r = r.child(b(
                    &format!("lang/{id}"),
                    label,
                    self.get("languages", cx) == id,
                ));
            }
            r
        };
        let p = &self.prefs;
        let idle = !self.recording && self.busy.is_none() && self.processing.is_none();
        let speech = self.get("speech", cx);
        match self.page {
            Page::Setup => {
                if !self.recording {
                    d = d.child(self.field("title", tr("Meeting title", "Tytuł spotkania")));
                    if self.id.is_some() {
                        d = d.child(b("rename", tr("Rename", "Zmień tytuł"), false));
                    }
                }
                d = d
                    .child(heading(tr("SPEECH", "TRANSKRYPCJA"), c.other))
                    .child(languages());
                if !self.recording {
                    let mut providers = row().gap(px(5.)).flex_wrap();
                    for (id, name) in [
                        ("whisper", "Whisper"),
                        ("gpt-live-transcribe", "OpenAI"),
                        ("gemini-transcribe-live-1", "Gemini"),
                    ] {
                        providers = providers.child(b(&format!("speech/{id}"), name, speech == id));
                    }
                    d = d.child(providers);
                }
                if speech == "whisper" && self.accounts["whisper"] == false {
                    d = d.child(self.small(tr(
                        "Place the whisper folder beside the EXE.",
                        "Umieść folder whisper obok pliku EXE.",
                    )));
                } else if speech == "whisper" {
                    d = d.child(self.small(tr(
                        "Whisper runs on this PC.",
                        "Whisper działa na tym komputerze.",
                    )));
                } else {
                    d = d.child(self.small(format!("{speech} · {}", p.account)));
                }
                d = d.child(self.audio_info(cx));
                if !self.recording {
                    d = d
                        .child(self.field(
                            "pair",
                            tr(
                                "One-on-one · other person's name",
                                "Rozmowa 1 na 1 · imię rozmówcy",
                            ),
                        ))
                        .child(self.field(
                            "context",
                            tr(
                                "Context for speech recognition",
                                "Kontekst dla transkrypcji",
                            ),
                        ))
                        .child(toggle(
                            "teams",
                            tr("Teams speakers", "Mówcy z Teams"),
                            p.teams,
                        ));
                }
                d = d
                    .child(self.field("goal", tr("Meeting goal", "Cel spotkania")))
                    .child(b("topic", tr("Save goal", "Zapisz cel"), false));
            }
            Page::Audio => {
                d = d.child(self.audio_info(cx)).child(
                    row()
                        .gap(px(6.))
                        .flex_wrap()
                        .child(b("refresh", tr("Refresh", "Odśwież"), false))
                        .child(b("defaults", tr("Use defaults", "Domyślne"), false)),
                );
                for mic in [true, false] {
                    d = d.child(heading(
                        if mic {
                            tr("MICROPHONES", "MIKROFONY")
                        } else {
                            tr("OUTPUTS", "WYJŚCIA")
                        },
                        c.other,
                    ));
                    for (i, (key, name, _)) in
                        self.devices.iter().enumerate().filter(|(_, t)| t.2 == mic)
                    {
                        let on = p.ids.contains(key);
                        d = d.child(
                            b(
                                &format!("device/{i}"),
                                &format!("{}  {name}", if on { "✓" } else { "○" }),
                                on,
                            )
                            .justify_start(),
                        );
                    }
                }
                if !self.recording {
                    d = d
                        .child(toggle(
                            "adaptive",
                            tr("Detect quiet speech", "Wykrywaj cichą mowę"),
                            p.adaptive,
                        ))
                        .child(toggle(
                            "voices",
                            tr("Local speaker detection", "Lokalne wykrywanie mówców"),
                            p.voices,
                        ))
                        .child(self.small(if self.accounts["voices"] == true {
                            "pyannote ✓"
                        } else {
                            tr("pyannote unavailable", "Brak pyannote")
                        }));
                }
            }
            Page::Language => {
                d = d
                    .child(languages())
                    .child(self.field(
                        "languages",
                        tr(
                            "Language codes, comma separated",
                            "Kody języków rozdzielone przecinkiem",
                        ),
                    ))
                    .child(toggle(
                        "polish",
                        tr("Mainly Polish (OpenAI)", "Głównie polski (OpenAI)"),
                        p.polish_context,
                    ))
                    .child(self.field(
                        "words",
                        tr(
                            "Vocabulary · one per line or comma",
                            "Słownik · nowe wiersze lub przecinki",
                        ),
                    ))
                    .child(save())
                    .child(toggle(
                        "learn_words",
                        tr("Learn repeated terms", "Dodawaj powtarzane pojęcia"),
                        p.learn_words,
                    ))
                    .child(toggle(
                        "learn_languages",
                        tr("Learn languages", "Dodawaj języki"),
                        p.learn_languages,
                    ));
                for (i, item) in self.suggestions.iter().enumerate() {
                    if let Some(text) = item["value"].as_str() {
                        d = d.child(
                            b(
                                &format!("add/{i}"),
                                &format!("+  {text}  ·  {}", item["count"]),
                                false,
                            )
                            .justify_start(),
                        );
                    }
                }
            }
            Page::Notes => {
                if self.recording || self.id.is_none() {
                    d = d.child(self.field(
                        "manual",
                        tr(
                            "My notes · saved when you stop",
                            "Moje notatki · zapis po zakończeniu",
                        ),
                    ));
                } else {
                    d = d.child(TextView::markdown("manual-saved", self.get("manual", cx)));
                }
                if self.id.is_some() {
                    if self.processing.is_none() {
                        d = d.child(b(
                            if self.recording { "summary" } else { "final" },
                            if self.recording {
                                tr("Refresh live notes", "Odśwież notatki")
                            } else {
                                tr("Generate full notes", "Utwórz pełną notatkę")
                            },
                            true,
                        ));
                    }
                    d = d.child(TextView::markdown("summary", self.summary.clone()));
                }
            }
            Page::Ask => {
                d = d
                    .child(self.field(
                        "question",
                        tr("Ask about the meeting", "Pytanie o spotkanie"),
                    ))
                    .child(self.field(
                        "attachment",
                        tr(
                            "Optional JPEG path · max 4 MiB",
                            "Ścieżka do JPEG · do 4 MiB",
                        ),
                    ));
                if self.reply.is_some() {
                    d = d.child(b("reply", tr("Cancel reply", "Anuluj odpowiedź"), false));
                }
                if self.processing.is_none() && self.id.is_some() {
                    d = d.child(b("ask", tr("Ask", "Zapytaj"), true));
                }
                for (i, q) in self.questions.iter().enumerate().rev() {
                    d = d.child(
                        column()
                            .gap(px(9.))
                            .p(px(11.))
                            .rounded(px(9.))
                            .bg(rgb(c.rail))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(q.question.clone()),
                            )
                            .child(TextView::markdown(
                                ("answer", i),
                                q.answer.clone().unwrap_or_default(),
                            ))
                            .child(b(
                                &format!("reply/{i}"),
                                tr("Reply", "Odpowiedz"),
                                self.reply == Some(i),
                            ))
                            .child(self.small(tr("Include in exported notes", "Dołącz do notatki")))
                            .child(
                                row()
                                    .gap(px(4.))
                                    .flex_wrap()
                                    .child(b(
                                        &format!("include-q/{i}"),
                                        tr("Question", "Pytanie"),
                                        q.question_in_note,
                                    ))
                                    .child(b(
                                        &format!("include-a/{i}"),
                                        tr("Answer", "Odpowiedź"),
                                        q.in_note,
                                    )),
                            ),
                    );
                }
            }
            Page::Hints => {
                if self.id.is_some() && self.processing.is_none() {
                    d = d.child(b("hint", tr("Get hint", "Podpowiedz"), true));
                }
                d = d
                    .child(toggle(
                        "auto",
                        tr(
                            "Automatic analysis and hints",
                            "Automatyczna analiza i podpowiedzi",
                        ),
                        p.automatic,
                    ))
                    .child(toggle(
                        "listen",
                        tr("Suggest while listening", "Podpowiadaj podczas słuchania"),
                        p.listen,
                    ));
                for hidden in [false, true] {
                    if hidden && self.hints.iter().any(|h| h.hidden) {
                        d = d.child(heading(tr("HISTORY", "HISTORIA"), c.muted));
                    }
                    for (i, h) in self
                        .hints
                        .iter()
                        .enumerate()
                        .filter(|(_, h)| h.hidden == hidden)
                    {
                        let mut card = column()
                            .p(px(11.))
                            .gap(px(8.))
                            .rounded(px(10.))
                            .bg(rgb(c.hint))
                            .child(heading(
                                format!(
                                    "{}   {}",
                                    h.kind,
                                    if h.pinned || hidden {
                                        String::new()
                                    } else {
                                        format!("{} s", h.remaining.as_secs())
                                    }
                                ),
                                c.other,
                            ))
                            .child(h.text.clone());
                        if h.details {
                            card = card.child(self.small(h.why.clone()));
                        }
                        d = d.child(
                            card.child(
                                row()
                                    .gap(px(4.))
                                    .flex_wrap()
                                    .child(b(&format!("pin/{i}"), tr("Pin", "Przypnij"), h.pinned))
                                    .child(b(&format!("why/{i}"), tr("Why?", "Powód"), h.details))
                                    .child(b(
                                        &format!("hide/{i}"),
                                        if hidden {
                                            tr("Restore", "Przywróć")
                                        } else {
                                            "×"
                                        },
                                        false,
                                    )),
                            ),
                        );
                    }
                }
            }
            Page::Topics => {
                d = d
                    .child(self.field("goal", tr("Meeting goal", "Cel spotkania")))
                    .child(self.field("topic", tr("New topic", "Nowy temat")))
                    .child(b(
                        "topic",
                        tr("Save goal and topic", "Zapisz cel i temat"),
                        true,
                    ));
                if self.id.is_some() {
                    d = d.child(b("memory", tr("Analyze topics", "Analizuj tematy"), false));
                }
                for (i, t) in self.topics.topics.iter().enumerate() {
                    let state = match t.status {
                        store::TopicStatus::Open => tr("Open", "Otwarty"),
                        store::TopicStatus::Covered => tr("Covered", "Omówiony"),
                        store::TopicStatus::Deferred => tr("Deferred", "Odłożony"),
                    };
                    d = d.child(
                        column()
                            .gap(px(5.))
                            .bg(rgb(c.hint))
                            .rounded(px(10.))
                            .p(px(11.))
                            .child(t.title.clone())
                            .child(self.small(t.detail.clone()))
                            .child(self.small(t.quote.clone()))
                            .child(b(&format!("cycle/{i}"), state, false)),
                    );
                }
            }
            Page::Review => {
                d = d.child(self.field("speaker", tr("Speaker", "Mówca")));
                if self.id.is_some() {
                    d = d.child(b(
                        "channel",
                        tr(
                            "Name all remote turns",
                            "Nazwij wszystkie wypowiedzi rozmówcy",
                        ),
                        false,
                    ));
                    if self.speaker_target.is_some() {
                        d = d.child(b("speaker", tr("Save speaker", "Zapisz mówcę"), true));
                    }
                    if self.recording {
                        d = d.child(self.small(tr(
                            "Choose a remote turn in the transcript.",
                            "Wybierz wypowiedź rozmówcy w transkrypcji.",
                        )));
                    } else if self.review.is_object() {
                        d = d.child(self.field("edit", tr("Turn text", "Treść wypowiedzi")));
                        if self.editing.is_some() {
                            d = d
                                .child(b("text", tr("Save text", "Zapisz tekst"), true))
                                .child(b(
                                    "repair",
                                    tr("Repair via OpenAI", "Napraw przez OpenAI"),
                                    false,
                                ));
                        }
                        d = d
                            .child(self.field("stamp", tr("Insert at second", "Wstaw w sekundzie")))
                            .child(b("insert", tr("Insert turn", "Wstaw wypowiedź"), false));
                        if self.review["undo"] == true {
                            d = d.child(b("undo", tr("Undo", "Cofnij"), false));
                        }
                        d = d.child(b(
                            "repair-all",
                            tr("Send issues to OpenAI", "Wyślij problemy do OpenAI"),
                            false,
                        ));
                        if let Some(rows) = self.review["rows"].as_array() {
                            for (i, t) in rows.iter().enumerate() {
                                d = d.child(
                                    b(
                                        &format!("row/{i}"),
                                        &format!(
                                            "{} {}  {}",
                                            if t["issue"].is_null() { "" } else { "!" },
                                            clock(t["start"].as_u64().unwrap_or_default()),
                                            t["text"].as_str().unwrap_or_default()
                                        ),
                                        self.editing == Some(i),
                                    )
                                    .justify_start(),
                                );
                            }
                        }
                    }
                }
            }
            Page::Models => {
                if idle {
                    d = d.child(
                        row()
                            .gap(px(5.))
                            .child(b(
                                "profile/personal",
                                tr("Personal", "Prywatne"),
                                p.account == "personal",
                            ))
                            .child(b("profile/work", tr("Work", "Praca"), p.account == "work")),
                    );
                    for (n, (provider, name)) in [
                        ("openai", "OpenAI"),
                        ("gemini", "Gemini"),
                        ("claude", "Claude"),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let status = self.accounts[&p.account][n].as_str().unwrap_or_default();
                        d = d.child(b(
                            &format!("provider/{provider}"),
                            &format!("{name}    {status}"),
                            self.provider == provider,
                        ));
                    }
                    d = d
                        .child(self.field(
                            "key",
                            tr(
                                "API key · Windows Credential Manager",
                                "Klucz API · Menedżer poświadczeń",
                            ),
                        ))
                        .child(
                            row()
                                .gap(px(6.))
                                .flex_wrap()
                                .child(b("key", tr("Save key", "Zapisz klucz"), true))
                                .child(b("forget", tr("Forget", "Usuń klucz"), false)),
                        )
                        .child(self.field("speech", tr("Speech model", "Model transkrypcji")))
                        .child(self.field(
                            "delay",
                            tr(
                                "Latency · low / medium / high",
                                "Opóźnienie · low / medium / high",
                            ),
                        ));
                }
                for (id, name) in [
                    ("ask_model", tr("Questions", "Pytania")),
                    ("hint_model", tr("Hints", "Podpowiedzi")),
                    ("memory_model", tr("Analysis", "Analiza")),
                    ("summary_model", tr("Live notes", "Notatki na żywo")),
                    ("final_model", tr("Full notes", "Pełna notatka")),
                ] {
                    d = d.child(self.field(id, name));
                }
                d = d.child(save());
                if idle {
                    d = d.child(b("models", tr("Fetch models", "Pobierz modele"), false));
                    for (n, (id, kind)) in self
                        .models
                        .iter()
                        .enumerate()
                        .filter(|(_, (_, kind))| **kind != "other")
                    {
                        let price = &self.prices["text"][id];
                        d = d.child(
                            b(&format!("choose/{n}"), &format!("{id} · {kind}"), false)
                                .justify_start(),
                        );
                        if !price.is_null() {
                            d = d.child(self.small(format!(
                                "{} / {} USD   ·   1M",
                                price["input"], price["output"]
                            )));
                        }
                    }
                }
            }
            Page::Prompts => {
                d = d
                    .child(toggle(
                        "auto_notes",
                        tr("Auto-refresh notes", "Odświeżaj notatki"),
                        p.auto_notes,
                    ))
                    .child(toggle(
                        "final",
                        tr("Full notes on stop", "Pełna notatka po zakończeniu"),
                        p.final_notes,
                    ))
                    .child(self.field(
                        "hint_seconds",
                        tr("Hints interval · s", "Podpowiedzi co · s"),
                    ))
                    .child(self.field(
                        "summary_seconds",
                        tr("Notes interval · s", "Notatki co · s"),
                    ));
                for (id, title) in [
                    ("hint_prompt", tr("Hints", "Podpowiedzi")),
                    ("memory_prompt", tr("Analysis", "Analiza")),
                    ("summary_prompt", tr("Notes", "Notatki")),
                    ("final_prompt", tr("Full notes", "Pełna notatka")),
                    ("ask_prompt", tr("Questions", "Pytania")),
                ] {
                    d = d.child(self.field(id, title));
                }
                d = d.child(save());
            }
            Page::Costs => {
                if idle {
                    d = d.child(b("prices", tr("Update prices", "Odśwież ceny"), false));
                }
                for line in &self.spending {
                    let report = if self.recording && self.id.as_deref() == line["id"].as_str() {
                        &self.meter["costs"]
                    } else {
                        &line["costs"]
                    };
                    let total = ["audio_usd", "repair_usd", "llm_usd"]
                        .iter()
                        .filter_map(|k| report[*k].as_f64())
                        .sum::<f64>();
                    d = d
                        .child(div().child(line["title"].as_str().unwrap_or_default().to_owned()))
                        .child(self.small(format!(
                            "{}   ·   {total:.4} USD  {}",
                            report["speech"].as_str().unwrap_or_default(),
                            if report["audio_usd"].is_null()
                                || report["missing"].as_u64().unwrap_or_default() > 0
                            {
                                tr("(partial)", "(częściowo)")
                            } else {
                                ""
                            }
                        )));
                }
            }
            Page::Tools => {
                d = d
                    .child(toggle("ui", "Polski / English", p.polish))
                    .child(toggle("theme", tr("Light theme", "Jasny motyw"), p.light));
                if idle {
                    d = d
                        .child(heading("MICROSOFT TEAMS", c.other))
                        .child(self.field("phrase", tr("Test phrase", "Fraza testowa")))
                        .child(b(
                            "teams",
                            if self.probe.is_some() {
                                tr("Stop test", "Zatrzymaj test")
                            } else {
                                tr("Test Teams", "Testuj Teams")
                            },
                            false,
                        ));
                    if let Some(info) = &self.probe {
                        d = d.child(
                            self.small(format!("{}   ·   {} ms", info["status"], info["age_ms"])),
                        );
                        if let Some(rows) = info["rows"].as_array() {
                            for r in rows {
                                d = d.child(format!("{} · {}", r["name"], r["text"]));
                            }
                        }
                        if let Some(name) = info["matched"].as_str() {
                            d = d.child(name.to_string());
                        }
                    }
                    d = d
                        .child(heading(
                            format!("MINUTA  {}", env!("CARGO_PKG_VERSION")),
                            c.other,
                        ))
                        .child(b(
                            "check",
                            tr("Check for updates", "Sprawdź aktualizacje"),
                            false,
                        ))
                        .child(b("releases", tr("Open releases", "Otwórz wydania"), false));
                    if let Some(ver) = self.update["available"].as_str() {
                        d = d.child(b(
                            "install",
                            &format!("{} {ver}", tr("Install", "Zainstaluj")),
                            true,
                        ));
                    } else if self.update.is_object() {
                        d = d.child(
                            self.small(
                                self.update["error"]
                                    .as_str()
                                    .unwrap_or(tr("Up to date", "Wersja aktualna"))
                                    .to_owned(),
                            ),
                        );
                    }
                }
            }
        }
        let mut panel = column()
            .w(px(if compact { 292. } else { 360. }))
            .flex_shrink_0()
            .bg(rgb(c.panel))
            .child(
                row()
                    .px(px(15.))
                    .h(px(48.))
                    .gap(px(8.))
                    .flex_shrink_0()
                    .bg(rgb(c.hint))
                    .text_color(rgb(c.other))
                    .child(icon(glyph, 17.))
                    .child(div().font_weight(FontWeight::BOLD).child(label)),
            );
        if let Some(mode) = self.processing {
            panel = panel.child(self.small(format!("  {mode}…")));
        }
        if !self.output.is_empty() && matches!(self.processing, Some("ask" | "summary")) {
            d = d.child(self.output.clone());
        }
        panel.child(
            column()
                .id(SharedString::from(format!("panel-{:?}", self.page)))
                .flex_1()
                .overflow_y_scroll()
                .on_hover(cx.listener(|v, over, _, _| v.hover = *over && v.page == Page::Hints))
                .child(d),
        )
    }
}
