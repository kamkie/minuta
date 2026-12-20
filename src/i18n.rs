#[cfg(not(test))]
use std::sync::atomic::{AtomicBool, Ordering};

// The window sets this locale independently of speech languages and custom prompts.
#[cfg(not(test))]
static POLISH: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
thread_local! { static POLISH:std::cell::Cell<bool>=const{std::cell::Cell::new(false)}; }

pub fn set_ui_language(language: &str) {
    #[cfg(not(test))]
    POLISH.store(language == "pl", Ordering::Relaxed);
    #[cfg(test)]
    POLISH.set(language == "pl");
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Language {
    English,
    Polish,
}

pub fn current() -> Language {
    #[cfg(not(test))]
    let polish = POLISH.load(Ordering::Relaxed);
    #[cfg(test)]
    let polish = POLISH.get();
    if polish {
        Language::Polish
    } else {
        Language::English
    }
}

impl Language {
    pub fn text(self, en: &'static str, pl: &'static str) -> &'static str {
        match self {
            Self::English => en,
            Self::Polish => pl,
        }
    }

    pub fn heading(self) -> &'static str {
        self.text("## Transcript", "## Transkrypcja")
    }

    pub fn speaker(self, name: &str) -> &str {
        match (self, name) {
            (Self::English, "Ja") => "Me",
            (Self::English, "Ja (muted)") => "Me (muted)",
            (Self::English, "Ja → Minuta") => "Me → Minuta",
            (Self::Polish, "Ja (muted)") => "Ja (wyciszony)",
            (Self::English, "Rozmówcy") => "Others",
            (Self::English, "Me") => "Me (remote)",
            (Self::English, "Others") => "Others (remote)",
            _ => name,
        }
    }

    pub fn caption(self, body: &str) -> std::borrow::Cow<'_, str> {
        if self == Self::English
            && let Some(text) = body.strip_prefix("[niepotwierdzone] ")
        {
            return format!("[unconfirmed] {text}").into();
        }
        body.into()
    }

    // The raw transcript is the alignment key for quality.json, even after a
    // language change. Translate only generated labels in the Markdown view.
    pub fn transcript(self, source: &str) -> String {
        if self == Self::Polish && !source.contains(crate::live::MUTED) {
            return source.to_owned();
        }
        let mut result = String::with_capacity(source.len());
        for line in source.split_inclusive('\n') {
            if let Some((time, rest)) = line.split_once("] ")
                && time.starts_with('[')
                && let Some((name, body)) = rest.split_once(" · ")
            {
                result.push_str(time);
                result.push_str("] ");
                result.push_str(self.speaker(name));
                result.push_str(" · ");
                result.push_str(&self.caption(body));
            } else {
                result.push_str(line);
            }
        }
        result
    }
}

#[test]
fn remote_names_remain_distinct_from_generic_labels() {
    let raw = "[00:01] Ja · Hi\n[00:02] Me · Hello\n[00:03] Others · Test";
    assert_eq!(Language::Polish.transcript(raw), raw);
    assert_eq!(
        Language::English.transcript(raw),
        "[00:01] Me · Hi\n[00:02] Me (remote) · Hello\n[00:03] Others (remote) · Test"
    );
}

pub fn tr(en: &'static str, pl: &'static str) -> &'static str {
    current().text(en, pl)
}

// Both format strings are checked by the compiler, including captured variables.
macro_rules! localized_format {
    ($language:expr, $en:literal, $pl:literal $(, $arg:expr)* $(,)?) => {
        match $language {
            $crate::i18n::Language::English => format!($en $(, $arg)*),
            $crate::i18n::Language::Polish => format!($pl $(, $arg)*),
        }
    };
}
