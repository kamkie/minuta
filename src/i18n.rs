use std::sync::atomic::{AtomicBool, Ordering};

// Minuta has one main window. The webview restores its preference before calling
// other commands. Speech languages and user prompts have their own settings.
static POLISH: AtomicBool = AtomicBool::new(false);

#[cfg_attr(feature = "webview", tauri::command)]
pub fn set_ui_language(language: &str) {
    POLISH.store(language == "pl", Ordering::Relaxed);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Language {
    English,
    Polish,
}

pub fn current() -> Language {
    if POLISH.load(Ordering::Relaxed) {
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
            (Self::English, "Rozmówcy") => "Others",
            (Self::English, "Me") => "Me (remote)",
            (Self::English, "Others") => "Others (remote)",
            _ => name,
        }
    }

    // The raw transcript is the alignment key for quality.json, even after a
    // language change. Translate only generated labels in the Markdown view.
    pub fn transcript(self, source: &str) -> String {
        if self == Self::Polish {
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
                if let Some(text) = body.strip_prefix("[niepotwierdzone] ") {
                    result.push_str("[unconfirmed] ");
                    result.push_str(text);
                } else {
                    result.push_str(body);
                }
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
