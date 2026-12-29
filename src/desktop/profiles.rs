//! Meeting-level routing is separate from the account's saved model choices.
use super::{view::column, *};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Device,
    Private,
    Cloud,
    Custom,
}
impl Mode {
    pub(super) fn parse(s: &str) -> Self {
        match s {
            "device" => Self::Device,
            "private" => Self::Private,
            "cloud" => Self::Cloud,
            _ => Self::Custom,
        }
    }
    pub(super) fn id(self) -> &'static str {
        match self {
            Self::Device => "device",
            Self::Private => "private",
            Self::Cloud => "cloud",
            Self::Custom => "custom",
        }
    }
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Device => tr("On device", "Na komputerze"),
            Self::Private => tr("Private meeting", "Spotkanie prywatne"),
            Self::Cloud => tr("Cloud live", "Na żywo w chmurze"),
            Self::Custom => tr(
                "Advanced · saved settings",
                "Zaawansowane · zapisane ustawienia",
            ),
        }
    }
    pub(super) fn reuse_live_track(self, status: &Value) -> bool {
        matches!(self, Self::Device | Self::Private) && status["live_track"] == true
    }
    pub(super) fn speech(self) -> Option<&'static str> {
        match self {
            Self::Device | Self::Private => Some(crate::cohere::ID),
            Self::Cloud => Some("gemini-transcribe-live-1"),
            Self::Custom => None,
        }
    }
}
impl Desktop {
    pub(super) fn default_mode(&self) -> Mode {
        self.prefs
            .profiles
            .get(&self.prefs.account)
            .and_then(|p| p.get("meeting_mode"))
            .map_or(Mode::Custom, |s| Mode::parse(s))
    }
    pub(super) fn mode(&self) -> Mode {
        if self.session.private_meeting {
            Mode::Private
        } else {
            self.session.mode.unwrap_or_else(|| self.default_mode())
        }
    }
    pub(super) fn private_meeting(&self) -> bool {
        self.mode() == Mode::Private
    }
    pub(super) fn analysis_enabled(&self) -> bool {
        self.prefs.analysis && !self.private_meeting()
    }
    pub(super) fn profile_options(&self, cx: &Context<Self>) -> Div {
        let mode = self.mode();
        let label = match mode {
            Mode::Device => tr(
                "Cohere · local audio and live captions. Analysis uses the account settings.",
                "Cohere · lokalne audio i napisy na żywo. Analiza według ustawień konta.",
            ),
            Mode::Private => tr(
                "Audio and text stay on this PC. Online analysis, audio repair and Astra are off, including on reopen.",
                "Audio i tekst zostają na komputerze. Analiza online, naprawa audio i Astra są wyłączone, także po ponownym otwarciu.",
            ),
            Mode::Cloud => tr(
                "Gemini Live 1 · audio sent to Google. Use Advanced for GPT Live and rolling Astra.",
                "Gemini Live 1 · audio trafia do Google. GPT Live i Astra na bieżąco są w ustawieniach zaawansowanych.",
            ),
            Mode::Custom => tr(
                "Use the saved transcription and review settings for this account.",
                "Użyj zapisanych ustawień transkrypcji i weryfikacji dla tego konta.",
            ),
        };
        let choices = [Mode::Device, Mode::Private, Mode::Cloud, Mode::Custom]
            .into_iter()
            .map(|m| (m.id(), m.label().into()))
            .collect();
        let mut d = column()
            .gap_1p5()
            .child(tr("Meeting mode", "Tryb spotkania"))
            .child(self.menu(A::MeetingMode, mode.id(), choices, cx))
            .child(self.small(label));
        if self.idle() && !self.session.private_meeting && mode != self.default_mode() {
            d = d
                .child(self.button(
                    A::SaveMode,
                    tr("Set as account default", "Ustaw jako domyślny dla konta"),
                    cx,
                ))
                .child(self.button(
                    A::MeetingMode("reset".into()),
                    tr("Use account default", "Użyj domyślnego trybu konta"),
                    cx,
                ));
        }
        d
    }
}
