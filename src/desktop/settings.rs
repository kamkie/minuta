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
impl Desktop {
    pub(super) fn needs(&self, cx: &App) -> Option<String> {
        let p = &self.prefs;
        let speech = self.get("speech", cx);
        if speech == "whisper" && self.accounts["whisper"] == false {
            return Some(t("Whisper files missing. Run whisper.ps1.").into());
        }
        if p.account.is_empty() && (p.analysis || speech != "whisper") {
            return Some(t("Choose an API account.").into());
        }
        let mut missing = Vec::new();
        for field in MODELS {
            if field != "speech" && (!p.analysis || field == "final_model" && !p.final_notes) {
                continue;
            }
            let model = self.get(field, cx);
            if model.is_empty() {
                return Some(t("Choose analysis models.").into());
            }
            if model == "whisper" {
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
    pub(super) fn pending_terms(&self, cx: &App) -> Vec<(usize, String)> {
        let cfg = self.config(cx);
        self.suggestions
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
                    || self.ui.ignored.iter().any(|s| s == term)
                    || current.iter().any(|s| norm(s) == norm(term))
                {
                    return None;
                }
                Some((i, if lang { language(term) } else { term }.into()))
            })
            .collect()
    }
    pub(super) fn set_profile(
        &mut self,
        account: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let local = (account.is_empty() || self.prefs.account.is_empty())
            && self.get("speech", cx) == "whisper";
        self.persist(cx)?;
        self.prefs.account = account.into();
        self.prefs.restore_profile();
        self.ui.ignored.clear();
        self.ui.learned.clear();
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
                    "speech" if local => "whisper".into(),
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
        if self.recording || !(self.prefs.analysis || self.get("speech", cx) != "whisper") {
            return;
        }
        self.fetch_models(w, cx);
    }
    pub(super) fn fetch_models(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let profile = self.prefs.account.clone();
        if profile.is_empty() || self.ui.loading.is_some() {
            return;
        }
        let speech_only = !self.prefs.analysis && self.ui.picker.is_empty();
        let enabled = PROVIDERS
            .into_iter()
            .enumerate()
            .filter_map(|(i, (key, _))| {
                if speech_only && key == "claude" {
                    return None;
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
            |_| async move {
                let mut errors = vec![];
                let mut results = BTreeMap::new();
                let mut refreshed = vec![];
                for name in enabled {
                    match crate::notes::list_models(name.to_string(), profile.clone()).await {
                        Ok(data) => {
                            refreshed.push(name);
                            results.extend(data);
                        }
                        Err(e) => errors.push(format!("{name} · {e}")),
                    }
                }
                Ok((profile, results, errors, refreshed))
            },
            |v, r, w, cx| {
                v.ui.loading = None;
                if let Ok((profile, results, errors, refreshed)) = r {
                    if v.prefs.account != profile {
                        v.fetch_models(w, cx);
                        return;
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
                    if !v.recording
                        && let Some((id, _)) = v.models.iter().rev().find(|(id, kind)| {
                            **kind == "analysis"
                                && ["mini", "flash", "flash-lite", "luna", "hydrogen"]
                                    .iter()
                                    .any(|suffix| id.ends_with(suffix))
                        })
                    {
                        for key in MODELS.into_iter().skip(1) {
                            if v.get(key, cx).is_empty() {
                                v.set(key, id, w, cx);
                            }
                        }
                    }
                }
            },
        );
    }
    pub(super) fn settings_action(
        &mut self,
        key: &str,
        arg: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<bool> {
        let idle = !self.recording && self.busy.is_none() && self.processing.is_none();
        let index = arg.parse::<usize>().unwrap_or_default();
        match key {
            "profile" if idle => self.set_profile(arg, w, cx)?,
            "key-account" if idle => {
                self.ui.key_profile = arg.into();
                self.clear_keys(w, cx);
            }
            "save-key" | "remove-key" if idle => {
                let name = format!("{arg}_key");
                let value = self.get(&name, cx);
                self.set(&name, "", w, cx);
                if key == "save-key" {
                    if value.trim().is_empty() {
                        return Ok(true);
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
                self.message = t(if key == "save-key" {
                    "Saved in Windows."
                } else {
                    "Saved key removed."
                })
                .into();
            }
            "picker" => {
                self.ui.picker = arg.into();
                self.ui.filter = if arg == "browse" { "all" } else { "analysis" }.into();
                self.set("model_search", "", w, cx);
                if self.models.is_empty() {
                    self.fetch_models(w, cx);
                }
            }
            "provider" => self.provider = arg.into(),
            "kind" => self.ui.filter = arg.into(),
            "models" => self.fetch_models(w, cx),
            "custom-model" if MODELS.iter().skip(1).any(|key| *key == self.ui.picker) => {
                let model = self.get("model_search", cx);
                if !model.trim().is_empty() {
                    self.set(&self.ui.picker, model.trim(), w, cx);
                    self.ui.picker.clear();
                    self.update_rates(cx);
                    self.persist(cx)?;
                }
            }
            "choose" => {
                if let Some((model, kind)) = self.models.iter().nth(index) {
                    let field = if *kind == "speech" {
                        "speech"
                    } else {
                        self.ui.picker.as_str()
                    };
                    if (*kind == "speech" && !idle) || *kind == "other" || field == "browse" {
                        return Ok(true);
                    }
                    self.set(field, model, w, cx);
                    self.ui.picker.clear();
                    self.persist(cx)?;
                }
            }
            "delay" if idle => {
                self.set("delay", arg, w, cx);
                self.persist(cx)?;
            }
            "hint-time" | "note-time" => {
                let field = if key == "hint-time" {
                    self.prefs.automatic = arg != "0";
                    "hint_seconds"
                } else {
                    self.prefs.auto_notes = arg != "0";
                    "summary_seconds"
                };
                self.set(field, arg, w, cx);
                self.persist(cx)?;
            }
            "lang-mode" | "term-mode" => {
                if key == "lang-mode" {
                    self.prefs.lang_mode = arg.into()
                } else {
                    self.prefs.term_mode = arg.into()
                }
                self.learn(w, cx);
                self.persist(cx)?;
            }
            "term-add" | "language-add" | "lang-remove" | "term-remove" => {
                let is_term = key.starts_with("term");
                let field = if is_term { "words" } else { "languages" };
                let mut list = entries(&self.get(field, cx));
                if key.ends_with("remove") {
                    if index < list.len() {
                        self.ui.ignored.push(list.remove(index));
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
                    let code = if !arg.is_empty() {
                        arg
                    } else if let Some(lang) = LANGUAGES
                        .iter()
                        .find(|l| l.0 == query)
                        .or_else(|| language_matches(&query).next())
                    {
                        lang.0
                    } else {
                        return Ok(true);
                    };
                    if !list.iter().any(|s| s == code) {
                        list.push(code.into());
                    }
                    self.set("language_search", "", w, cx);
                }
                self.set(field, list.join(", "), w, cx);
                self.apply(cx)?;
            }
            "files-ref" | "image" | "import-teams" => self.choose_files(key.to_owned(), w, cx),
            "apply-teams" if idle => {
                self.review(
                    crate::quality::Action::Speakers {
                        matches: self.ui.comparison.matches.clone(),
                    },
                    w,
                    cx,
                );
            }
            "gap" if idle => {
                if let Some((ms, name, text)) = self.ui.comparison.gaps.get(index) {
                    self.review(
                        crate::quality::Action::Insert {
                            start: *ms,
                            name: name.clone(),
                            text: text.clone(),
                        },
                        w,
                        cx,
                    );
                }
            }
            "unknown" => {
                self.set("speaker", "Rozmówcy", w, cx);
                self.click("speaker", w, cx);
            }
            _ => return Ok(false),
        }
        self.ui.menu.clear();
        Ok(true)
    }
}

pub(super) const MODELS: [&str; 6] = [
    "speech",
    "memory_model",
    "hint_model",
    "ask_model",
    "summary_model",
    "final_model",
];
impl Preferences {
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
