use super::actions::entries;
use super::*;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

pub(super) const PROVIDERS: [(&str, &str); 3] = [
    ("openai", "OpenAI"),
    ("gemini", "Gemini"),
    ("claude", "Claude"),
];
pub(super) const LANGUAGES: &[(&str, &str, &str)] = &[
    ("pl", "Polish", "polski"),
    ("en", "English", "angielski"),
    ("de", "German", "niemiecki"),
    ("fr", "French", "francuski"),
    ("es", "Spanish", "hiszpański"),
    ("it", "Italian", "włoski"),
    ("uk", "Ukrainian", "ukraiński"),
    ("cs", "Czech", "czeski"),
    ("sk", "Slovak", "słowacki"),
    ("nl", "Dutch", "niderlandzki"),
    ("pt", "Portuguese", "portugalski"),
    ("da", "Danish", "duński"),
    ("sv", "Swedish", "szwedzki"),
    ("no", "Norwegian", "norweski"),
    ("fi", "Finnish", "fiński"),
    ("ru", "Russian", "rosyjski"),
    ("zh", "Chinese", "chiński"),
    ("ja", "Japanese", "japoński"),
    ("ko", "Korean", "koreański"),
    ("ar", "Arabic", "arabski"),
    ("he", "Hebrew", "hebrajski"),
    ("hi", "Hindi", "hindi"),
    ("tr", "Turkish", "turecki"),
    ("bg", "Bulgarian", "bułgarski"),
    ("hr", "Croatian", "chorwacki"),
    ("sr", "Serbian", "serbski"),
    ("sl", "Slovenian", "słoweński"),
    ("hu", "Hungarian", "węgierski"),
    ("ro", "Romanian", "rumuński"),
    ("el", "Greek", "grecki"),
    ("et", "Estonian", "estoński"),
    ("lv", "Latvian", "łotewski"),
    ("lt", "Lithuanian", "litewski"),
    ("id", "Indonesian", "indonezyjski"),
    ("vi", "Vietnamese", "wietnamski"),
    ("th", "Thai", "tajski"),
    ("af", "Afrikaans", "afrikaans"),
    ("am", "Amharic", "amharski"),
    ("az", "Azerbaijani", "azerbejdżański"),
    ("be", "Belarusian", "białoruski"),
    ("bn", "Bangla", "bengalski"),
    ("bs", "Bosnian", "bośniacki"),
    ("ca", "Catalan", "kataloński"),
    ("cy", "Welsh", "walijski"),
    ("eu", "Basque", "baskijski"),
    ("fa", "Persian", "perski"),
    ("ga", "Irish", "irlandzki"),
    ("gl", "Galician", "galicyjski"),
    ("gu", "Gujarati", "gudżarati"),
    ("hy", "Armenian", "ormiański"),
    ("is", "Icelandic", "islandzki"),
    ("ka", "Georgian", "gruziński"),
    ("kk", "Kazakh", "kazachski"),
    ("km", "Khmer", "khmerski"),
    ("kn", "Kannada", "kannada"),
    ("lo", "Lao", "laotański"),
    ("mk", "Macedonian", "macedoński"),
    ("ml", "Malayalam", "malajalam"),
    ("mn", "Mongolian", "mongolski"),
    ("mr", "Marathi", "marathi"),
    ("ms", "Malay", "malajski"),
    ("mt", "Maltese", "maltański"),
    ("my", "Burmese", "birmański"),
    ("ne", "Nepali", "nepalski"),
    ("pa", "Punjabi", "pendżabski"),
    ("ps", "Pashto", "paszto"),
    ("si", "Sinhala", "syngaleski"),
    ("sq", "Albanian", "albański"),
    ("sw", "Swahili", "suahili"),
    ("ta", "Tamil", "tamilski"),
    ("te", "Telugu", "telugu"),
    ("ur", "Urdu", "urdu"),
    ("uz", "Uzbek", "uzbecki"),
    ("yue", "Cantonese", "kantoński"),
    ("zh-cn", "Chinese (China)", "chiński (Chiny)"),
    ("zh-tw", "Chinese (Taiwan)", "chiński (Tajwan)"),
    (
        "zh-hk",
        "Chinese (Hong Kong SAR China)",
        "chiński (SRA Hongkong [Chiny])",
    ),
];
pub(super) fn norm(text: &str) -> String {
    text.to_lowercase()
        .replace('ł', "l")
        .nfd()
        .filter(|c| !is_combining_mark(*c))
        .collect()
}
pub(super) fn brand(id: &str) -> &'static str {
    if id == crate::cohere::ID {
        return "Cohere";
    }
    if id == "whisper" {
        return "Whisper";
    }
    match crate::notes::provider(id) {
        "claude" => "Claude",
        "gemini" => "Gemini",
        _ => "OpenAI",
    }
}
pub(super) fn language(code: &str) -> &str {
    LANGUAGES
        .iter()
        .find(|r| r.0 == code)
        .map_or(code, |r| tr(r.1, r.2))
}
pub(super) fn language_matches(
    query: &str,
) -> impl Iterator<Item = &'static (&'static str, &'static str, &'static str)> {
    let q = norm(query);
    LANGUAGES
        .iter()
        .filter(move |&&(k, a, b)| k.contains(&q) || norm(a).contains(&q) || norm(b).contains(&q))
}
pub(super) fn custom_id(id: &str) -> bool {
    id.starts_with(|c: char| c.is_ascii_alphanumeric())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._:-".contains(c))
        && !id.eq_ignore_ascii_case("whisper")
        && !id.eq_ignore_ascii_case(crate::cohere::ID)
}

// Treat numeric version parts as numbers and prefer a stable alias over a dated snapshot.
fn model_order(id: &str) -> (bool, std::cmp::Reverse<String>) {
    use std::sync::LazyLock;
    static SNAPSHOT: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"-[0-9]{4}-?[0-9]{2}-?[0-9]{2}$").unwrap());
    static DIGITS: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"[0-9]+").unwrap());
    let sortable = DIGITS.replace_all(id, |n: &regex::Captures| format!("{:0>16}", &n[0]));
    (
        SNAPSHOT.is_match(id),
        std::cmp::Reverse(sortable.into_owned()),
    )
}

fn quick_model<'a>(ids: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    use std::sync::LazyLock;
    static FAST: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^(gpt-[0-9.]+-luna|gemini-[0-9.]+-hydrogen|claude-haiku-[0-9-]+)$")
            .unwrap()
    });
    ids.filter_map(|id| {
        let fast = FAST.is_match(id);
        (fast
            || ["-mini", "-flash-lite", "-flash"]
                .iter()
                .any(|ending| id.ends_with(ending)))
        .then_some((!fast, id))
    })
    .min_by_key(|(fallback, id)| (*fallback, model_order(id)))
    .map(|(_, id)| id)
}

impl Desktop {
    pub(super) fn configured_services(&self) -> impl Iterator<Item = &'static str> + '_ {
        PROVIDERS.iter().enumerate().filter_map(|(i, (key, _))| {
            if *key == "openai" && self.uses_plan() {
                return (self.accounts["chatgpt"][&self.prefs.account]["allowed"] == true)
                    .then_some(*key);
            }
            self.accounts[&self.prefs.account][i]
                .as_str()
                .is_some_and(|v| !v.is_empty())
                .then_some(*key)
        })
    }

    fn recommended(&self, source: &str) -> Option<&str> {
        let mut ids = self
            .models
            .iter()
            .filter(|(id, kind)| **kind == "analysis" && crate::notes::provider(id) == source)
            .map(|(id, _)| id.as_str());
        quick_model(ids.clone()).or_else(|| {
            if source == "openai" && self.uses_plan() {
                ids.next()
            } else {
                None
            }
        })
    }

    pub(super) fn suggest_models(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.recording || !self.analysis_enabled() || self.prefs.account.is_empty() {
            return;
        }
        let preferred = if self.uses_plan() {
            "openai"
        } else {
            crate::notes::provider(&self.get("speech", cx))
        };
        let source = self
            .configured_services()
            .min_by_key(|key| *key != preferred);
        if let Some(id) = source.and_then(|key| self.recommended(key)) {
            for field in MODELS.into_iter().skip(1) {
                if self.get(field, cx).is_empty() {
                    self.set(field, id, w, cx);
                }
            }
        }
        self.update_rates(cx);
    }

    pub(super) fn model_choices(&self, cx: &App) -> Vec<(&str, &'static str, usize)> {
        let browse = self.ui.picker == "browse";
        let selected = self.get(if browse { "speech" } else { &self.ui.picker }, cx);
        let query = norm(self.get("model_search", cx).trim());
        let mut rows = Vec::new();
        for (i, key) in self.configured_services().enumerate() {
            if self.provider != "all" && self.provider != key {
                continue;
            }
            let recommended = self.recommended(key);
            for (id, kind) in &self.models {
                if crate::notes::provider(id) != key
                    || (self.ui.filter != "all" && self.ui.filter != *kind)
                    || !norm(&format!("{} {id}", brand(id))).contains(&query)
                {
                    continue;
                }
                let quick = if browse {
                    matches!(
                        id.as_str(),
                        "gpt-live-transcribe"
                            | "gpt-transcribe"
                            | "gemini-transcribe-live-1"
                            | "gemini-3.5-transcribe-live"
                    )
                } else {
                    recommended == Some(id.as_str())
                };
                let group = if *id == selected {
                    0
                } else if *kind == "speech" && model_order(id).0 {
                    100
                } else if quick {
                    1
                } else {
                    i + 2
                };
                rows.push((id.as_str(), *kind, group));
            }
        }
        rows.sort_by_cached_key(|(id, _, group)| (*group, model_order(id)));
        rows
    }

    pub(super) fn needs(&self, cx: &App) -> Option<String> {
        let p = &self.prefs;
        let speech = self.get("speech", cx);
        if speech == crate::cohere::ID && self.accounts["cohere"] == false {
            return Some(
                tr(
                    "Cohere files missing. Run cohere.ps1.",
                    "Brak plików Cohere. Uruchom cohere.ps1.",
                )
                .into(),
            );
        }
        if speech == "whisper" && self.accounts["whisper"] == false {
            return Some(t("Whisper files missing. Run whisper.ps1.").into());
        }
        if p.account.is_empty() && (self.analysis_enabled() || !crate::cohere::local(&speech)) {
            return Some(t("Choose an account").into());
        }
        let mut missing = Vec::new();
        for field in MODELS {
            if !self.uses_model(field, cx) {
                continue;
            }
            if field != "speech"
                && (!self.analysis_enabled() || field == "final_model" && !p.final_notes)
            {
                continue;
            }
            let model = self.get(field, cx);
            if model.is_empty() {
                return Some(t("Choose analysis models.").into());
            }
            if field != "speech" && crate::notes::provider(&model) == "openai" && self.uses_plan() {
                if self.accounts["chatgpt"][&p.account]["allowed"] != true {
                    return Some(t("ChatGPT plan unavailable").into());
                }
                continue;
            }
            if crate::cohere::local(&model) {
                continue;
            }
            if let Some((index, (_, name))) = PROVIDERS
                .iter()
                .enumerate()
                .find(|(_, (_, name))| *name == brand(&model))
                && self.accounts[&p.account][index]
                    .as_str()
                    .unwrap_or_default()
                    .is_empty()
                && !missing.contains(name)
            {
                missing.push(*name);
            }
        }
        (!missing.is_empty()).then(|| format!("{}{}", t("Missing API key · "), missing.join(", ")))
    }
    pub(super) fn word_badge(&self, word: &str) -> Option<&'static str> {
        let key = norm(word);
        if self.session.automatic_words.contains(&key) {
            Some(t("Added automatically"))
        } else if self
            .session
            .initial_words
            .as_ref()
            .is_some_and(|initial| !initial.contains(&key))
        {
            Some(t("Added this session"))
        } else {
            None
        }
    }

    pub(super) fn vocabulary_count(&self, cx: &App) -> (usize, usize) {
        let words = entries(&self.get("words", cx));
        let added = self.session.initial_words.as_ref().map_or(0, |initial| {
            words.iter().filter(|w| !initial.contains(&norm(w))).count()
        });
        (words.len(), added)
    }
    pub(super) fn pending_terms(&self, cx: &App) -> Vec<(usize, String)> {
        let cfg = self.config(cx);
        let mut pending = self
            .suggestions
            .iter()
            .enumerate()
            .filter_map(|(i, item)| {
                let term = item["value"].as_str()?;
                let lang = item["kind"] == "language";
                let mode = if lang {
                    &self.prefs.lang_mode
                } else {
                    &self.prefs.term_mode
                };
                let current = if lang { &cfg.languages } else { &cfg.keywords };
                if mode == "off"
                    || self.session.ignored.iter().any(|s| s == term)
                    || current.iter().any(|s| norm(s) == norm(term))
                {
                    return None;
                }
                Some((i, if lang { language(term) } else { term }.into()))
            })
            .collect::<Vec<_>>();
        pending.sort_by_key(|(_, term)| !self.session.corrected_terms.contains(term));
        pending
    }
    pub(super) fn set_profile(
        &mut self,
        account: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let speech = self.get("speech", cx);
        let local =
            (account.is_empty() || self.prefs.account.is_empty()) && crate::cohere::local(&speech);
        let mode = self.mode();
        self.persist(cx)?;
        self.prefs.account = account.into();
        self.prefs.restore_profile();
        // Keep the prepared meeting local without changing the new account's defaults.
        self.session.mode = match (mode, self.default_mode()) {
            (Mode::Private, _) => Some(Mode::Private),
            (Mode::Device, Mode::Cloud | Mode::Custom) => Some(Mode::Device),
            _ => None,
        };
        self.session.ignored.clear();
        self.session.learned.clear();
        self.session.initial_words = None;
        self.session.automatic_words.clear();
        self.session.term_page = 0;
        self.suggestions.clear();
        self.cached_models(cx);
        self.ui.picker.clear();
        for key in MODELS.into_iter().chain(["languages"]) {
            let saved = self
                .prefs
                .fields
                .get(key)
                .cloned()
                .unwrap_or_else(|| match key {
                    "languages" => "pl, en".into(),
                    "speech" if local => speech.clone(),
                    "speech"
                        if self.uses_plan()
                            && self.accounts["whisper"] == true
                            && self.accounts[account][0] == "" =>
                    {
                        "whisper".into()
                    }
                    "speech"
                        if self.accounts[account][0] == ""
                            && self.accounts[account][1]
                                .as_str()
                                .is_some_and(|v| !v.is_empty()) =>
                    {
                        "gemini-transcribe-live-1".into()
                    }
                    "speech" => "gpt-live-transcribe".into(),
                    _ => String::new(),
                });
            self.set(key, saved, w, cx);
        }
        self.set(
            "words",
            self.prefs
                .glossary
                .get(account)
                .cloned()
                .unwrap_or_default(),
            w,
            cx,
        );
        self.persist(cx)?;
        self.sync_models(w, cx);
        Ok(())
    }
    pub(super) fn cached_models(&mut self, cx: &App) {
        self.models.clear();
        self.ui.catalog_error.clear();
        if let Some(models) = self.prefs.catalog.get(&self.prefs.account) {
            for (id, kind) in models {
                self.models.insert(
                    id.clone(),
                    match kind.as_str() {
                        "speech" => "speech",
                        "analysis" => "analysis",
                        _ => "other",
                    },
                );
            }
        }
        self.update_rates(cx);
    }
    pub(super) fn update_rates(&mut self, cx: &App) {
        self.prices = crate::catalog::model_prices(
            self.models
                .keys()
                .cloned()
                .chain(MODELS.map(|key| self.get(key, cx)))
                .collect(),
        );
    }
    pub(super) fn sync_models(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.ui.catalog_checked = Some(Instant::now());
        self.suggest_models(w, cx);
        if self.recording
            || !(self.analysis_enabled() || !crate::cohere::local(&self.get("speech", cx)))
        {
            return;
        }
        self.fetch_models(w, cx);
    }
    pub(super) fn fetch_models(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let profile = self.prefs.account.clone();
        if profile.is_empty() || self.ui.loading.is_some() {
            return;
        }
        let speech_only = !self.analysis_enabled() && self.ui.picker.is_empty();
        let enabled = PROVIDERS
            .into_iter()
            .enumerate()
            .filter_map(|(i, (key, _))| {
                if speech_only && key == "claude" {
                    return None;
                }
                if key == "openai"
                    && self.uses_plan()
                    && self.accounts["chatgpt"][&profile]["allowed"] == true
                {
                    return Some(key);
                }
                self.accounts[&profile][i]
                    .as_str()
                    .filter(|v| !v.is_empty())
                    .map(|_| key)
            })
            .collect::<Vec<_>>();
        if enabled.is_empty() {
            return;
        }
        self.ui.loading = Some(profile.clone());
        let chat = self.accounts["chatgpt"][&profile].clone();
        let force = !self.ui.picker.is_empty();
        if !self.recording {
            self.task(
                w,
                cx,
                move |b| async move { crate::catalog::refresh_prices(&b, force).await },
                |v, r, _, cx| {
                    if matches!(r, Ok(None)) {
                        v.ui.catalog_checked = None;
                    }
                    v.update_rates(cx);
                },
            );
        }
        self.task(
            w,
            cx,
            |b| async move {
                let mut errors = vec![];
                let mut results = BTreeMap::new();
                let mut refreshed = vec![];
                for name in enabled {
                    match crate::notes::catalog(&b.root, name, &profile).await {
                        Ok(data) => {
                            refreshed.push(name);
                            results.extend(data);
                        }
                        Err(e) => errors.push(format!("{name} · {e}")),
                    }
                }
                Ok((profile, results, errors, refreshed, chat))
            },
            |v, r, w, cx| {
                v.ui.loading = None;
                if let Ok((profile, results, errors, refreshed, chat)) = r {
                    if v.prefs.account != profile || v.accounts["chatgpt"][&profile] != chat {
                        v.fetch_models(w, cx);
                        return;
                    }
                    if !errors.is_empty() && v.uses_plan() {
                        v.accounts["chatgpt"][&profile] =
                            crate::chatgpt::status(&v.backend.root, &profile);
                    }
                    v.models
                        .retain(|id, _| !refreshed.contains(&crate::notes::provider(id)));
                    v.models.extend(results);
                    v.prefs.catalog.insert(
                        profile,
                        v.models
                            .iter()
                            .map(|(id, kind)| (id.clone(), kind.to_string()))
                            .collect(),
                    );
                    v.ui.catalog_error = errors.join(" ");
                    v.update_rates(cx);
                    v.suggest_models(w, cx);
                    if let Err(e) = v.persist(cx) {
                        v.message = e;
                    }
                }
            },
        );
    }
    pub(super) fn delay_enabled(&self, cx: &App) -> bool {
        let speech = self.get("speech", cx);
        self.idle() || self.recording && speech.starts_with("gpt-") && speech.contains("-live")
    }
    pub(super) fn settings_action(
        &mut self,
        action: A,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let idle = self.idle();
        match action {
            A::ChatUsage => cx.open_url(crate::chatgpt::USAGE),
            A::CancelLogin => {
                if let Some(cancel) = self.ui.login_cancel.take() {
                    let _ = cancel.send(());
                }
            }
            A::ChatLogin(_) | A::ChatLogout if idle => self.chat_action(action, w, cx)?,
            A::ChatPlan(_) if !self.working() => self.chat_action(action, w, cx)?,
            A::Profile(arg) if idle => self.set_profile(&arg, w, cx)?,
            A::KeyAccount(arg) if idle => {
                self.accounts["chatgpt"][&arg] = crate::chatgpt::status(&self.backend.root, &arg);
                self.ui.key_profile = arg;
                self.clear_keys(w, cx);
            }
            A::SaveKey(arg) | A::RemoveKey(arg) if idle => {
                let name = format!("{arg}_key");
                let value = self.get(&name, cx);
                self.set(&name, "", w, cx);
                if matches!(action, A::SaveKey(_)) {
                    if value.trim().is_empty() {
                        return Ok(());
                    }
                    crate::credentials::save_key(
                        arg.into(),
                        self.ui.key_profile.clone(),
                        value.trim().into(),
                    )?
                } else {
                    crate::credentials::forget_key(arg.into(), self.ui.key_profile.clone())?;
                }
                if let Some(data) = self.prefs.catalog.get_mut(&self.ui.key_profile) {
                    data.retain(|id, _| crate::notes::provider(id) != arg);
                }
                self.ui.catalog_checked = None;
                self.cached_models(cx);
                self.refresh(w, cx);
                self.ui.confirm(t(if matches!(action, A::SaveKey(_)) {
                    "Saved in Windows."
                } else {
                    "Saved key removed."
                }));
            }
            A::Picker(arg) => {
                self.ui.picker = arg.into();
                self.provider = "all".into();
                self.ui.filter = if arg == "browse" {
                    "speech"
                } else {
                    "analysis"
                }
                .into();
                self.set("model_search", "", w, cx);
                if !arg.is_empty() {
                    self.fields["model_search"].update(cx, |field, cx| field.focus(w, cx));
                    if self.models.is_empty() {
                        self.fetch_models(w, cx);
                    }
                }
            }
            A::Provider(arg) => self.provider = arg.into(),
            A::Kind(arg) => self.ui.filter = arg.into(),
            A::Models => self.fetch_models(w, cx),
            A::CustomModel | A::Choose(_) | A::ChooseFirst if !self.prefs.account.is_empty() => {
                let browse = self.ui.picker == "browse";
                if !(browse && idle || MODELS.iter().skip(1).any(|key| *key == self.ui.picker)) {
                    return Ok(());
                }
                let expected = if browse { "speech" } else { "analysis" };
                let query = self.get("model_search", cx);
                let mut choices = self
                    .model_choices(cx)
                    .into_iter()
                    .filter(|(_, kind, _)| *kind == expected);
                let id = match action {
                    A::Choose(ref arg) => choices.find(|(id, _, _)| *id == arg).map(|r| r.0),
                    A::ChooseFirst => choices.next().map(|r| r.0),
                    _ => None,
                }
                .or_else(|| {
                    (!matches!(action, A::Choose(_))
                        && !browse
                        && custom_id(query.trim())
                        && !self.models.contains_key(query.trim()))
                    .then_some(query.trim())
                })
                .map(str::to_owned);

                if let Some(id) = id {
                    if self.recording
                        && self.ui.picker == "memory_model"
                        && self.get(&self.ui.picker, cx) != id
                    {
                        self.switch_analysis_model();
                    }
                    self.set(if browse { "speech" } else { &self.ui.picker }, &id, w, cx);
                    self.ui.picker.clear();
                    self.suggest_models(w, cx);
                    self.update_rates(cx);
                    self.persist(cx)?;
                } else if query.trim().eq_ignore_ascii_case("whisper") {
                    return Err(t("Whisper is for transcription only.").into());
                }
            }
            A::CompactAt(arg) => {
                if let Ok(limit) = arg.parse::<u64>()
                    && (1..=crate::pricing::LONG_CONTEXT_INPUT).contains(&limit)
                {
                    self.prefs.compact_at = limit;
                    self.persist(cx)?;
                }
            }
            A::Cadence(arg) => {
                if arg == self.prefs.cadence {
                    return Ok(());
                }
                self.prefs.cadence = arg;
                let now = self.ms();
                if self.session.hint_due.is_some() {
                    self.session.hint_due = Some(now + self.prefs.turn_delay());
                }
                self.persist(cx)?;
            }
            A::Delay(arg) if self.delay_enabled(cx) => {
                self.set("delay", arg, w, cx);
                self.apply(cx)?;
            }
            A::Effort(field, value) => {
                let model = self.get(field, cx);
                let levels = crate::notes::effort::levels(&model);
                if !levels.is_empty()
                    && (matches!(value.as_str(), "auto" | "default")
                        || levels.contains(&value.as_str()))
                {
                    let profile = self
                        .prefs
                        .profiles
                        .entry(self.prefs.account.clone())
                        .or_default();
                    profile.insert(format!("{field}:effort:{model}"), value);
                    self.persist(cx)?;
                }
            }
            A::HintTime(arg) => {
                self.prefs.automatic = arg != "0";
                self.persist(cx)?;
            }
            A::NoteTime(arg) => {
                let on = arg != "0";
                if on && !self.prefs.auto_notes {
                    // Speech analyzed without notes stays out of their queue.
                    let drafts = &mut self.session.drafts;
                    drafts.noted.extend(&drafts.covered);
                }
                self.prefs.auto_notes = on;
                self.persist(cx)?;
            }
            A::LangMode(ref arg) | A::TermMode(ref arg) => {
                if matches!(action, A::LangMode(_)) {
                    self.prefs.lang_mode = arg.clone()
                } else {
                    self.prefs.term_mode = arg.clone()
                }
                self.learn(w, cx);
                self.persist(cx)?;
            }
            A::TermAdd | A::LanguageAdd(_) | A::LangRemove(_) | A::TermRemove(_) => {
                let is_term = matches!(action, A::TermAdd | A::TermRemove(_));
                let field = if is_term { "words" } else { "languages" };
                let mut list = entries(&self.get(field, cx));
                if let A::TermRemove(index) | A::LangRemove(index) = action {
                    if index < list.len() {
                        let removed = list.remove(index);
                        if is_term {
                            self.session.automatic_words.remove(&norm(&removed));
                        }
                        self.session
                            .learned
                            .retain(|(k, term)| *k != field || term != &removed);
                        self.session.ignored.push(removed);
                    }
                } else if is_term {
                    for value in entries(&self.get("term_input", cx)) {
                        if !list.iter().any(|s| norm(s) == norm(&value)) {
                            list.push(value)
                        }
                    }
                    self.set("term_input", "", w, cx);
                } else {
                    let query = self.get("language_search", cx).trim().to_lowercase();
                    let code = if let A::LanguageAdd(arg) = action
                        && !arg.is_empty()
                    {
                        arg
                    } else if let Some(lang) = LANGUAGES
                        .iter()
                        .find(|l| l.0 == query)
                        .or_else(|| language_matches(&query).next())
                    {
                        lang.0
                    } else {
                        return Ok(());
                    };
                    if !list.iter().any(|s| s == code) {
                        list.push(code.into());
                    }
                    self.set("language_search", "", w, cx);
                }
                self.set(field, list.join(", "), w, cx);
                self.apply(cx)?;
            }
            A::FilesRef | A::FolderRef | A::Image | A::ImportTeams => {
                self.choose_files(action, w, cx)
            }
            A::ApplyTeams if idle => {
                self.review(
                    crate::quality::Action::Speakers {
                        matches: self.session.comparison.matches.clone(),
                    },
                    w,
                    cx,
                );
            }
            A::EditGap(index) if idle => {
                if let Some((_, _, text)) = self.session.comparison.gaps.get(index) {
                    self.editing = None;
                    self.session.gap = Some(index);
                    self.set("edit", text, w, cx);
                }
            }
            A::Gap(index) if idle && self.session.gap == Some(index) => {
                if let Some((ms, name, _)) = self.session.comparison.gaps.get(index) {
                    self.review(
                        crate::quality::Action::Insert {
                            start: *ms,
                            name: name.clone(),
                            text: self.get("edit", cx),
                        },
                        w,
                        cx,
                    );
                }
            }
            A::Unknown => {
                self.set("speaker", t("Others"), w, cx);
            }
            _ => return Ok(()),
        }
        self.ui.menu.clear();
        Ok(())
    }
}

// Reserve the same space for Undo on every page so accepting a term
// does not move the start of the page when the Undo button first appears.
pub(super) fn term_page(width: f32, total: usize, page: usize) -> (usize, std::ops::Range<usize>) {
    let capacity = (((width - 150.) / 87.) as usize).clamp(1, 5);
    let last = total.saturating_sub(1) / capacity;
    let page = page.min(last);
    let start = page * capacity;
    (page, start..(start + capacity).min(total))
}

pub(super) const MODELS: [&str; 4] = ["speech", "memory_model", "ask_model", "final_model"];
impl Preferences {
    pub(super) fn effort(&self, field: &str, model: &str) -> &str {
        self.profiles
            .get(&self.account)
            .and_then(|p| p.get(&format!("{field}:effort:{model}")))
            .map_or("auto", String::as_str)
    }

    pub(super) fn restore_profile(&mut self) {
        for name in MODELS.into_iter().chain(["languages"]) {
            self.fields.remove(name);
            if let Some(value) = self.profiles.get(&self.account).and_then(|p| p.get(name)) {
                self.fields.insert(name.into(), value.clone());
            }
        }
    }
    pub(super) fn remember_profile(&mut self) {
        let profile = self.profiles.entry(self.account.clone()).or_default();
        for name in MODELS.into_iter().chain(["languages"]) {
            if let Some(value) = self.fields.get(name) {
                profile.insert(name.into(), value.clone());
            }
        }
    }
}
impl Preferences {
    pub(super) fn turn_delay(&self) -> u64 {
        if self.cadence == "fast" {
            0
        } else {
            self.pace(900)
        }
    }
    pub(super) fn pace(&self, ms: u64) -> u64 {
        match self.cadence.as_str() {
            "fast" => ms / 2,
            "economy" => ms * 2,
            _ => ms,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{custom_id, quick_model};
    #[test]
    fn recommends_fast_available_aliases_in_numeric_order() {
        for (ids, expected) in [
            (
                [
                    "claude-haiku-8",
                    "claude-haiku-10-20260101",
                    "claude-haiku-9",
                ],
                "claude-haiku-9",
            ),
            (["gpt-9-mini", "gpt-10-mini", "other"], "gpt-10-mini"),
            (
                ["gemini-4-flash", "gemini-3-hydrogen", "gemini-pro"],
                "gemini-3-hydrogen",
            ),
        ] {
            assert_eq!(quick_model(ids.into_iter()), Some(expected));
        }
        assert!(custom_id("custom.Model-v1:2"));
        for bad in ["WHISPER", "one two", "/fake", ""] {
            assert!(!custom_id(bad));
        }
    }
}
