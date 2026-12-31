//! Native UI strings and selected Lucide icons used by GPUI.

pub(super) fn prompt(key: &str) -> &'static str {
    t(match key {
        "ask_prompt" => {
            "Reply in the language of the question. Start with a direct answer. Cite relevant statements and identify any missing facts needed to reach a conclusion."
        }
        "summary_prompt" => {
            "Write in English. Group related observations under clear topic titles. Capture decisions, actions, owners, deadlines and open questions. Update earlier facts when someone confirms or corrects them."
        }
        "hint_prompt" => {
            "Make each cue short enough to use immediately. Lead with the most useful next move. In conversation, give me words I can say. While testing alone, give me a concrete next check."
        }
        "final_prompt" => {
            "Write in English. Lead with a concise overview, key decisions, assigned actions and test results. Group the supporting details by topic. Preserve technical terms, uncertainty, speakers and timestamps. Separate suggestions from commitments."
        }
        _ => "",
    })
}

gpui_kit::assets::icon_assets!(pub(super) Icons, [
    GripVertical, ChevronUp, ChevronDown, ChevronRight, Headphones, AudioLines, Activity, KeyRound, ChartColumn, Folder,
    Copy, Download, PanelLeft, MessageSquareText, SquareTerminal, Mic, MicOff, VolumeX,
    FileText, Sun, Moon, Globe, RotateCcwClock,
    Sparkles, Pencil, SpellCheck, Play, NotebookPen, Lightbulb,
    ListChecks, ClipboardCheck, Layers, BookOpen, Pin, X,
]);

pub(super) fn icon_svg(path: &str) -> std::borrow::Cow<'static, [u8]> {
    use gpui_kit::AssetSource;
    Icons
        .load(path)
        .expect("embedded icons")
        .expect("registered Lucide icon")
}

/// Inter SemiBold, 11.25 px (SIL Open Font License 1.1).
/// Each path is rotated clockwise within a 16 px stripe.
/// Keep the intrinsic length with the asset so GPUI can lay it out before painting.
pub(super) fn rail_label(page: super::Page) -> (&'static str, &'static [u8], f32) {
    use super::Page;
    let polish = crate::i18n::current() == crate::i18n::Language::Polish;
    match (page, polish) {
        (Page::Audio, _) => ("Audio", include_bytes!("../../icons/rail/audio.svg"), 33.),
        (Page::Models, false) => ("Models", include_bytes!("../../icons/rail/models.svg"), 41.),
        (Page::Costs, false) => ("Costs", include_bytes!("../../icons/rail/costs.svg"), 33.),
        (Page::Language, false) => (
            "Languages",
            include_bytes!("../../icons/rail/languages.svg"),
            61.,
        ),
        (Page::Prompts, false) => (
            "Prompts",
            include_bytes!("../../icons/rail/prompts.svg"),
            48.,
        ),
        (Page::Keys, false) => (
            "Accounts",
            include_bytes!("../../icons/rail/accounts.svg"),
            54.,
        ),
        (Page::Models, true) => (
            "Modele",
            include_bytes!("../../icons/rail/models-pl.svg"),
            42.,
        ),
        (Page::Costs, true) => (
            "Koszty",
            include_bytes!("../../icons/rail/costs-pl.svg"),
            39.,
        ),
        (Page::Language, true) => (
            "Języki",
            include_bytes!("../../icons/rail/languages-pl.svg"),
            37.,
        ),
        (Page::Prompts, true) => (
            "Prompty",
            include_bytes!("../../icons/rail/prompts-pl.svg"),
            48.,
        ),
        (Page::Keys, true) => (
            "Konta",
            include_bytes!("../../icons/rail/accounts-pl.svg"),
            34.,
        ),
        _ => unreachable!("not a settings tab: {page:?}"),
    }
}

fn minutes(seconds: u64) -> String {
    if seconds < 60 {
        localized_format!(crate::i18n::current(), "{seconds}s", "{seconds} s")
    } else {
        format!("{}m {}s", seconds / 60, seconds % 60)
    }
}

/// The length of a meeting: "45s", "6m 59s" or "1h 12m".
pub(super) fn duration(ms: u64) -> String {
    let seconds = ms / 1000;
    if seconds < 3600 {
        minutes(seconds)
    } else {
        format!("{}h {}m", seconds / 3600, seconds / 60 % 60)
    }
}

pub(super) fn lag_label(seconds: u64, pending: Option<usize>) -> String {
    let lang = crate::i18n::current();
    if pending == Some(0) {
        return t("Caught up").into();
    }
    let duration = minutes(seconds);
    match pending {
        None => localized_format!(lang, "{duration} behind", "{duration} w tyle"),
        Some(1) => localized_format!(
            lang,
            "{duration} behind · 1 turn",
            "{duration} w tyle · 1 wyp."
        ),
        Some(n) => localized_format!(
            lang,
            "{duration} behind · {n} turns",
            "{duration} w tyle · {n} wyp."
        ),
    }
}

/// The short form for a pill: "Topics: 22s · 3t".
pub(super) fn lane_label(name: &str, seconds: u64, turns: Option<usize>) -> String {
    let lang = crate::i18n::current();
    if seconds == 0 && turns.unwrap_or_default() == 0 {
        return format!("{name}: {}", t("Caught up"));
    }
    let time = minutes(seconds);
    match turns {
        None => format!("{name}: {time}"),
        Some(n) => localized_format!(lang, "{name}: {time} · {n}t", "{name}: {time} · {n} wyp."),
    }
}

pub(super) fn t(key: &str) -> &str {
    if crate::i18n::current() == crate::i18n::Language::English {
        return key;
    }
    match key {
        "Caught up" => "Nadąża",
        "Microphone processing" => "Przetwarzanie mikrofonu",
        "Speaker echo suppression" => "Eliminacja echa głośników",
        "Needs both microphone and computer audio." => "Wymaga mikrofonu i dźwięku komputera.",
        "Live only; turn off with headphones. Saved audio stays raw." => {
            "Tylko na żywo; wyłącz w słuchawkach. Nagranie bez zmian."
        }
        "Noise reduction" => "Redukcja szumu",
        "Off" => "Wyłączona",
        "Near-field" => "Bliski",
        "Far-field" => "Daleki",
        "OpenAI mic filter: near-field for headsets, far-field for desk mics." => {
            "Filtr OpenAI: bliski dla słuchawek, daleki dla biurka."
        }
        "Microphone boost (+12 dB)" => "Wzmocnienie mikrofonu (+12 dB)",
        "Up to 4× for OpenAI. Keep off if speakers bleed into mic." => {
            "Do 4× dla OpenAI. Wyłącz, gdy głośniki przebijają do mikrofonu."
        }
        "Device priority" => "Priorytety urządzeń",
        "Drag to reorder. Minuta uses the first available device in each list." => {
            "Przeciągnij, aby zmienić kolejność. Minuta używa pierwszego dostępnego urządzenia z każdej listy."
        }
        "Windows default first" => "Najpierw domyślne Windows",
        "Follow Windows" => "Według Windows",
        "Custom order" => "Własna kolejność",
        "Move up" => "Przenieś wyżej",
        "Move down" => "Przenieś niżej",
        "Remove offline device" => "Usuń odłączone urządzenie",
        "Active" => "Aktywne",
        "Standby" => "W rezerwie",
        "Offline" => "Odłączone",
        "Windows default" => "Domyślne Windows",
        "No devices connected" => "Brak podłączonych urządzeń",
        "Waiting for a microphone" => "Oczekiwanie na mikrofon",
        "Waiting for computer audio" => "Oczekiwanie na dźwięk komputera",
        "Both audio channels are off" => "Oba kanały dźwięku są wyłączone",
        "All apps playing through this output are recorded." => {
            "Nagrywane są wszystkie aplikacje korzystające z tego wyjścia."
        }
        "Overlapping audio" => "Nakładające się wypowiedzi",
        "Automatic correction" => "Automatyczna korekta",
        "Manual edit" => "Ręczna zmiana",
        "Transcript repair" => "Naprawa transkrypcji",
        "Unexpected script" => "Nieoczekiwany alfabet",
        "Hidden from transcript" => "Ukryto w transkrypcji",
        "Original wording" => "Pierwotna treść",
        "Displayed wording" => "Wyświetlana treść",
        "Click for details" => "Kliknij, aby zobaczyć szczegóły",
        "No hints yet." => "Nie ma jeszcze podpowiedzi.",
        "No matching hints." => "Brak pasujących podpowiedzi.",
        "Hide context" => "Ukryj kontekst",
        "Listening. Select “Get hint” for a follow-up." => {
            "Słucham. Wybierz „Podpowiedz”, aby uzyskać pytanie uzupełniające."
        }
        "Waiting for the answer. Select “Get hint” to ask now." => {
            "Czekam na odpowiedź. Wybierz „Podpowiedz”, aby uzyskać sugestię teraz."
        }
        "The subject changed. Select “Get hint” for a suggestion." => {
            "Temat się zmienił. Wybierz „Podpowiedz”, aby uzyskać sugestię."
        }
        "The speaker is still talking. Select “Get hint” to use the live caption." => {
            "Wypowiedź nadal trwa. Wybierz „Podpowiedz”, aby użyć bieżących napisów."
        }
        "Too little context for a hint." => "Za mało kontekstu na podpowiedź.",
        "The relevant hint is already visible." => "Odpowiednia podpowiedź jest już widoczna.",
        "No suggestion from the model this time." => {
            "Tym razem model nie zaproponował podpowiedzi."
        }
        "No new hint matched the conversation." => "Żadna nowa podpowiedź nie pasowała do rozmowy.",
        "Nothing to add right now." => "Na razie nie ma nic do dodania.",
        "Could not read hints." => "Nie udało się odczytać podpowiedzi.",
        "Search provider models" => "Szukaj wśród modeli dostawców",
        "No matching provider models." => "Brak pasujących modeli dostawcy.",
        "Selected and recommended" => "Wybrane i polecane",
        "Wait for the first complete turn." => "Poczekaj na pierwszą pełną wypowiedź.",
        "Preparing full meeting notes…" => "Przygotowuję pełną notatkę ze spotkania…",
        "Choose an account and a model for questions." => "Wybierz konto i model dla pytań.",
        "No saved answer." => "Brak zapisanej odpowiedzi.",
        "After the meeting" => "Po spotkaniu",
        "Live" => "Na żywo",
        "With image" => "Ze zdjęciem",
        "Set API key" => "Ustaw klucz API",
        "Whisper is for transcription only." => "Whisper służy wyłącznie do transkrypcji.",
        "No matching models. Enter a custom model ID." => {
            "Brak pasujących modeli. Możesz wpisać własny identyfikator."
        }
        "Analysis" => "Analiza",
        "Other" => "Inne",
        "Image exceeds the 4 MiB limit." => "Obraz przekracza limit 4 MiB.",
        "High priority" => "Wysoki priorytet",
        "Add language?" => "Dodać język?",
        "Inferred goal" => "Rozpoznany cel",
        "Role" => "Rola",
        "Focus" => "Główny temat",
        "My notes" => "Moje notatki",
        "Working note" => "Notatka robocza",
        "Details" => "Szczegóły",
        "Questions" => "Pytania",
        "Hint" => "Podpowiedź",
        "Live notes" => "Notatka na żywo",
        "Make each cue short enough to use immediately. Lead with the most useful next move. In conversation, give me words I can say. While testing alone, give me a concrete next check." => {
            "Każda podpowiedź ma być krótka i przydatna od razu. Zacznij od najważniejszej. Podczas rozmowy podaj zdanie, które mogę powiedzieć. Gdy testuję samodzielnie, zaproponuj konkretną rzecz do sprawdzenia."
        }
        "Live analysis · Topics and Hints" => "Analiza na żywo · Tematy i podpowiedzi",
        "One request updates Topics, Hints and live notes. Edit their prompts in Prompts." => {
            "Jedno żądanie aktualizuje tematy, podpowiedzi i notatki na żywo. Instrukcje edytujesz w sekcji Prompty."
        }
        "Live analysis cache" => "Cache analizy na żywo",
        "Dismiss" => "Odrzuć",
        "Pause this hint" => "Wstrzymaj tę podpowiedź",
        "Resume this hint" => "Wznów tę podpowiedź",
        "＋ Add folder" => "＋ Dodaj folder",
        "Add TXT, MD or CSV files, or a folder of them. Minuta reads files directly in the folder and sends relevant excerpts with live analysis and questions." => {
            "Dodaj pliki TXT, MD lub CSV albo folder z nimi. Minuta czyta pliki bezpośrednio w folderze i wysyła pasujące fragmenty podczas analizy na żywo i zadawania pytań."
        }
        "Topics and live notes" => "Tematy i notatki na żywo",
        "Effort" => "Wysiłek",
        "Auto" => "Autom.",
        "Default" => "Domyślny",
        "None" => "Brak",
        "High" => "Wysoki",
        "Very high" => "Bardzo wysoki",
        "Maximum" => "Maksymalny",
        "Topics" => "Tematy",
        "Topics & transcript corrections" => "Tematy i korekty transkrypcji",
        "Previous suggestions" => "Poprzednie propozycje",
        "Next suggestions" => "Następne propozycje",
        "Vocabulary entries" => "Słowa w słowniku",
        "Added this session" => "Dodano w tej sesji",
        "Pending suggestions" => "Oczekujące propozycje",
        "Hidden from the strip" => "Niewidoczne na pasku",
        "Added automatically" => "Dodano automatycznie",
        "Conversation analysis" => "Analiza rozmowy",
        "Meeting goal" => "Cel spotkania",
        "Follow the conversation" => "Na podstawie rozmowy",
        "Change" => "Zmień",
        "Done" => "Gotowe",
        "＋ Add topic" => "＋ Dodaj temat",
        "Later" => "Na później",
        "Reopen" => "Otwórz ponownie",
        "Mark covered" => "Oznacz jako omówione",
        "Defer" => "Odłóż na później",
        "Remove topic" => "Usuń temat",
        "Show covered" => "Pokaż omówione",
        "Hide covered" => "Ukryj omówione",
        "Show in transcript" => "Pokaż w transkrypcji",
        "Undo" => "Cofnij",
        "Why?" => "Dlaczego?",
        "Hint history" => "Historia podpowiedzi",
        "Search hints" => "Szukaj w podpowiedziach",
        "New wording" => "Inaczej",
        "Undo dismiss" => "Przywróć",
        "Collapse" => "Zwiń",
        "Expand" => "Rozwiń",
        "Reply" => "Odpowiedz",
        "Clarify" => "Doprecyzuj",
        "Revisit" => "Wróć",
        "Challenge" => "Zweryfikuj",
        "Suggest" => "Proponuj",
        "Remind" => "Przypomnij",
        "Meeting goal and topics" => "Cel i tematy spotkania",
        "What do you want to achieve? What’s your role?" => {
            "Co chcesz osiągnąć? Jaka jest Twoja rola?"
        }
        "Reference files" => "Materiały pomocnicze",
        "Models and account" => "Modele i konto",
        "Languages and vocabulary" => "Języki i słownik",
        "Prompts" => "Prompty",
        "Audio" => "Dźwięk",
        "Costs and response times" => "Koszty i czasy odpowiedzi",
        "Accounts" => "Konta",
        "Profile" => "Profil",
        "ChatGPT and API keys" => "ChatGPT i klucze API",
        "ChatGPT plan · Accounts" => "Plan ChatGPT · Konta",
        "ChatGPT plan" => "Plan ChatGPT",
        "OpenAI analysis" => "Analiza OpenAI",
        "ChatGPT plan unavailable" => "Plan ChatGPT niedostępny",
        "ChatGPT plan paused" => "Wstrzymano użycie planu ChatGPT",
        "Using ChatGPT plan" => "Korzystasz z planu ChatGPT",
        "Using paid API key" => "Korzystasz z płatnego klucza API",
        "Sign in or add an API key below." => "Zaloguj się lub dodaj klucz API poniżej.",
        "Continue with ChatGPT" => "Kontynuuj z ChatGPT",
        "Use ChatGPT plan" => "Użyj planu ChatGPT",
        "Switch to paid API key" => "Przełącz na płatny klucz API",
        "Manage usage" => "Zarządzaj użyciem",
        "Manage ChatGPT usage" => "Zarządzaj użyciem ChatGPT",
        "Sign out" => "Wyloguj",
        "Finish signing in in your browser." => "Dokończ logowanie w przeglądarce.",
        "Cancel sign-in" => "Anuluj logowanie",
        "Waiting for ChatGPT…" => "Czekam na ChatGPT…",
        "Updating account…" => "Aktualizuję konto…",
        "Use another ChatGPT account" => "Użyj innego konta ChatGPT",
        "ChatGPT covers analysis only. Use local Whisper or a provider key for transcription. Switching to paid API use is manual." => {
            "Plan ChatGPT obejmuje tylko analizę. Do transkrypcji użyj lokalnego Whisper lub klucza dostawcy. Na płatne API przełączasz się ręcznie."
        }
        "API keys" => "Klucze API",
        "New meeting" => "Nowe spotkanie",
        "Test Teams" => "Sprawdź Teams",
        "Recent meetings" => "Ostatnie spotkania",
        "API costs" => "Koszty API",
        "Meetings folder" => "Folder spotkań",
        "Updates" => "Aktualizacje",
        "Meeting list" => "Lista spotkań",
        "Metrics" => "Metryki",
        "Light theme" => "Jasny motyw",
        "Dark theme" => "Ciemny motyw",
        "Meeting title" => "Tytuł spotkania",
        "Ready to record" => "Gotowe do nagrania",
        "Start recording" => "Rozpocznij nagrywanie",
        "Pause" => "Wstrzymaj",
        "Stop" => "Zakończ",
        "Before the meeting" => "Przed spotkaniem",
        "Meeting goal and topics ›" => "Cel i tematy spotkania ›",
        "Microphone" => "Mikrofon",
        "Computer" => "Komputer",
        "Live transcript" => "Transkrypcja na żywo",
        "↓ Live" => "↓ Na żywo",
        "Vocabulary ›" => "Słownik ›",
        "Get hint" => "Podpowiedz",
        "Refresh" => "Odśwież",
        "Rename meeting" => "Zmień tytuł",
        "Suggest another title" => "Zaproponuj inny tytuł",
        "Cancel" => "Anuluj",
        "Save" => "Zapisz",
        "Meeting files" => "Pliki spotkania",
        "Copy meeting path" => "Kopiuj ścieżkę do folderu spotkania",
        "Meeting saved" => "Spotkanie zapisane",
        "Meeting path copied" => "Skopiowano ścieżkę do folderu spotkania",
        "Resume" => "Wznów",
        "Final note" => "Notatka końcowa",
        "Detailed notes" => "Notatki szczegółowe",
        "No detailed notes for this meeting." => "Brak szczegółowych notatek z tego spotkania.",
        "No final note. Open Detailed notes." => {
            "Brak notatki końcowej. Otwórz notatki szczegółowe."
        }
        "Transcript" => "Transkrypcja",
        "Transcript proofreading" => "Korekta transkrypcji",
        "Selected turn review" => "Korekta wybranej wypowiedzi",
        "Quality" => "Jakość",
        "No saved questions yet. Ask about this meeting." => {
            "Nie ma jeszcze zapisanych pytań. Możesz zapytać o treść tego spotkania."
        }
        "Analysis is off. Enable it in Models and account to ask questions via the API." => {
            "Analiza jest wyłączona. Aby zadać pytanie przez API, włącz ją w panelu Modele i konto."
        }
        "Ask about this meeting" => "Dopytaj o spotkanie",
        "Update and restart" => "Aktualizuj i uruchom ponownie",
        "Check again" => "Sprawdź ponownie",
        "GitHub releases" => "Wydania na GitHubie",
        "Quality review" => "Kontrola jakości",
        "Fix automatically" => "Popraw automatycznie",
        "Undo change" => "Cofnij zmianę",
        "Regenerate notes" => "Utwórz ponownie notatkę",
        "Audio repair sends selected clips to OpenAI gpt-transcribe. Text and speaker edits leave existing notes unchanged." => {
            "Poprawianie audio wysyła wybrane fragmenty do OpenAI · gpt-transcribe. Zmiany tekstu i mówców pozostawiają wcześniejszą notatkę bez zmian."
        }
        "Compare with Teams" => "Porównaj z Teams",
        "Needs review" => "Do sprawdzenia",
        "Uncertain speakers" => "Niepewni mówcy",
        "Corrected" => "Poprawione",
        "All" => "Wszystkie",
        "Teams comparison" => "Porównanie Teams",
        "Who said this?" => "Kto to powiedział?",
        "Speaker" => "Rozmówca",
        "Others" => "Rozmówcy",
        "Apply to all computer audio (1:1), keeping manual edits" => {
            "Cały kanał komputera (1:1) poza ręcznymi korektami"
        }
        "Local · USD 0" => "Lokalnie · 0 USD",
        "Open the transcript in Teams and keep the meeting window visible. Compare these entries with the ones in Teams." => {
            "W aplikacji Teams otwórz panel transkrypcji i pozostaw okno rozmowy widoczne. Porównaj poniższe wpisy z tym, co widzisz w Teams."
        }
        "Recent entries" => "Ostatnie wpisy z panelu",
        "Check speaker match" => "Sprawdź przypisanie wypowiedzi",
        "End test" => "Zakończ test",
        "Choose UTF-8 TXT, MD or CSV files. Minuta searches them locally and sends relevant excerpts to the hint and question models during this meeting." => {
            "Wybierz pliki TXT, MD lub CSV w UTF-8. Minuta przeszuka je lokalnie i wyśle pasujące fragmenty do modeli podpowiedzi i pytań podczas tego spotkania."
        }
        "＋ Add files" => "＋ Dodaj pliki",
        "What would you like to follow up on?" => "O co chcesz dopytać?",
        "Add" => "Dodaj",
        "Your notes will be saved locally with this meeting." => {
            "Notatki zapiszą się lokalnie razem ze spotkaniem."
        }
        "Questions only" => "Tylko pytania",
        "Answer instructions" => "Instrukcja odpowiedzi",
        "All meetings" => "Wszystkie spotkania",
        "Ask about the meeting or paste an image…" => "Zapytaj o rozmowę lub wklej obraz…",
        "Question for the assistant" => "Pytanie do asystenta",
        "Add image" => "Dodaj zdjęcie",
        "Remove image" => "Usuń zdjęcie",
        "Ask" => "Zapytaj",
        "Period" => "Okres",
        "Estimates include ChatGPT plan calls at API prices. These calls do not add API charges. Older estimates use saved token totals and may omit cache-write fees." => {
            "Szacunki obejmują wywołania z planu ChatGPT według cen API. Te wywołania nie zwiększają opłat API. Starsze szacunki bazują na zapisanych sumach tokenów i mogą pomijać opłaty za zapis w pamięci podręcznej."
        }
        "New estimates use the rates available at the time of each request. Discounts, taxes and free allowances are excluded. Microphone and computer audio are billed separately. Gemini transcription uses an average rate." => {
            "Nowe szacunki wykorzystują stawki dostępne w chwili każdego wywołania. Nie uwzględniają rabatów, podatków ani darmowych limitów. Mikrofon i dźwięk komputera są rozliczane osobno. Transkrypcja Gemini korzysta ze stawki uśrednionej."
        }
        "Microphones · Me" => "Mikrofony · Ja",
        "Computer audio · Others" => "Dźwięk komputera · Rozmówcy",
        "API account" => "Konto API",
        "Choose an account" => "Wybierz konto",
        "Personal" => "Prywatne",
        "Work" => "Służbowe",
        "OpenAI · gpt-transcribe (per phrase)" => "OpenAI · gpt-transcribe (po frazie)",
        "Whisper · local, per phrase" => "Whisper · lokalnie, po frazie",
        "Transcript model locked until Stop. Analysis models and effort apply on the next request." => {
            "Model transkrypcji jest zablokowany do zatrzymania nagrania. Modele analizy i poziom rozumowania zmienią się przy następnym żądaniu."
        }
        "Live latency changes apply at the next pause." => {
            "Zmiana opóźnienia zadziała przy najbliższej przerwie w mowie."
        }
        "Live latency is unavailable for this transcription model." => {
            "Ten model nie obsługuje zmiany opóźnienia w trakcie nagrania."
        }
        "tokens" => "tokenów",
        "Compact OpenAI context at" => "Skróć kontekst OpenAI po",
        "After this many input tokens, the next update starts from the meeting board and recent speech." => {
            "Po osiągnięciu progu kolejna aktualizacja użyje stanu spotkania i ostatnich wypowiedzi."
        }
        "Topics & Hints cadence" => "Częstotliwość tematów i podpowiedzi",
        "Fast" => "Szybko",
        "Balanced" => "Standardowo",
        "Economy" => "Oszczędnie",
        "Fast analyzes completed turns immediately." => {
            "Tryb szybki analizuje wypowiedzi od razu po ich zakończeniu."
        }
        "Built-in" => "Wbudowany",
        "Provider snapshots" => "Wersje z datą od dostawcy",
        "Spoken notes" => "Notatki głosowe",
        "Improve speaker attribution" => "Popraw przypisanie mówców",
        "Latency" => "Opóźnienie",
        "Minimal" => "Minimalne",
        "Low" => "Małe",
        "Medium" => "Średnie",
        "High · more context" => "Duże · więcej kontekstu",
        "Highest" => "Największe",
        "Minimal displays captions sooner. Higher latency gives the model more context." => {
            "Minimalne opóźnienie przyspiesza wyświetlanie tekstu. Większe daje modelowi więcej kontekstu."
        }
        "Meeting context" => "Kontekst tego spotkania",
        "Topic, projects, names…" => "Temat spotkania, projekty, imiona…",
        "Detect quiet speech" => "Wykrywaj cichą mowę",
        "Speaker settings are locked while recording or paused. Stop recording to change them." => {
            "Ustawienia mówców są zablokowane podczas nagrywania i pauzy. Aby je zmienić, zatrzymaj nagrywanie."
        }
        "Voice commands when muted in Teams" => "Polecenia głosowe po wyciszeniu w Teams",
        "Speaker names from the Teams transcript" => "Nazwy mówców z panelu transkrypcji Teams",
        "Open the transcript in Teams to match names to speech." => {
            "Otwórz transkrypcję w Teams, aby dopasować nazwiska do wypowiedzi."
        }
        "Local speaker detection · pyannote" => "Lokalne rozpoznawanie mówców · pyannote",
        "Numbers voices in computer audio after a few seconds. Teams names and manual edits take priority." => {
            "Po kilku sekundach nadaje numery mówcom w dźwięku z komputera. Nazwy z Teams i ręczne poprawki mają pierwszeństwo."
        }
        "Local speakers · Nemotron 3 + WhisperX" => {
            "Lokalne rozpoznawanie mówców · Nemotron 3 + WhisperX"
        }
        "Local speaker detection" => "Lokalne rozpoznawanie mówców",
        "Labels computer audio live and separates speakers within each turn after Stop. Teams names and manual edits take priority." => {
            "Rozpoznaje głosy z komputera na żywo. Po zatrzymaniu rozdziela wypowiedzi mówców. Nazwy z Teams i ręczne poprawki mają pierwszeństwo."
        }
        "Run speakers.ps1 to install local speaker detection, then restart Minuta." => {
            "Uruchom speakers.ps1, aby zainstalować rozpoznawanie mówców, a następnie uruchom Minutę ponownie."
        }
        "Starting speaker detection…" => "Uruchamiam rozpoznawanie mówców…",
        "Speaker detection unavailable" => "Rozpoznawanie mówców niedostępne",
        "Edit whole turn" => "Edytuj całą wypowiedź",
        "One-on-one" => "Rozmowa 1:1",
        "Remote speaker" => "Rozmówca z komputera",
        "Detect from Teams" => "Wykryj z Teams",
        "Assistant" => "Asystent",
        "After Stop" => "Po zatrzymaniu",
        "One temporary audio session for captions, topics, hints and notes." => {
            "Jedna tymczasowa sesja audio do napisów, tematów, podpowiedzi i notatek."
        }
        "Codex follows the meeting with folder context, web search and Q&A." => {
            "Codex śledzi spotkanie, korzysta z folderu i sieci oraz odpowiada na pytania."
        }
        "Terra tracks topics and hints live. Astra writes the note after Stop." => {
            "Terra śledzi tematy i podpowiada na żywo. Astra pisze notatkę po zatrzymaniu."
        }
        "Saved mode · Live drafts from text" => "Zapisany tryb · Szkice na żywo z tekstu",
        "Saved mode · Live drafts with Codex audio" => {
            "Zapisany tryb · Szkice na żywo z audio przez Codex"
        }
        "Delta updates + resegment" => "Aktualizacje przyrostowe i korekta podziału wypowiedzi",
        "Speakers" => "Mówcy",
        "Context folder" => "Folder kontekstu",
        "Choose" => "Wybierz",
        "Clear" => "Wyczyść",
        "Fast mode" => "Tryb szybki",
        "Web search" => "Wyszukiwanie w sieci",
        "Stop answer" => "Przerwij odpowiedź",
        "Questions after Stop · fallback model" => "Pytania po zatrzymaniu · model zapasowy",
        "Voice commands" => "Polecenia głosowe",
        "Read-only. Web queries use meeting content." => {
            "Tylko odczyt. Wyszukiwanie w sieci korzysta z treści spotkania."
        }
        "Codex thread unavailable. Using the profile’s question model." => {
            "Wątek Codex niedostępny. Pytania obsługuje model z profilu."
        }
        "Cached" => "Z pamięci",
        "Read-only access can extend beyond this folder." => {
            "Dostęp tylko do odczytu może obejmować też inne foldery."
        }
        "Live audio & resegment" => "Audio na żywo i korekta podziału wypowiedzi",
        "Text only" => "Tylko tekst",
        "2-lane audio" => "Audio osobno",
        "1-session audio" => "Audio w sesji",
        "Keep in Codex Desktop" => "Zachowaj w Codex Desktop",
        "Temporary session. Nothing saved in Codex Desktop." => {
            "Sesja tymczasowa bez zapisu w Codex Desktop."
        }
        "One session hears speech and voice commands and updates everything. Codex Desktop keeps the clips." => {
            "Jedna sesja słucha rozmowy i poleceń głosowych oraz aktualizuje wszystko. Codex Desktop zachowuje te nagrania."
        }
        "One session hears speech and voice commands and updates everything. Nothing saved in Codex Desktop." => {
            "Jedna sesja słucha rozmowy i poleceń głosowych oraz aktualizuje wszystko. Bez zapisu w Codex Desktop."
        }
        "Saved in Codex Desktop (~/.codex)." => "Zapis w Codex Desktop (~/.codex).",
        "Codex thread" => "Wątek Codex",
        "Copy thread ID" => "Kopiuj ID wątku",
        "Codex thread ID copied" => "Skopiowano ID wątku Codex",
        "Open in Codex" => "Otwórz w Codex",
        "Skip this update" => "Pomiń tę aktualizację",
        "Check and repair the transcript" => "Sprawdzaj i poprawiaj transkrypcję",
        "Selected audio goes to gpt-transcribe during and after recording. Automatic analysis also proofreads the transcript. Additional usage applies." => {
            "Wybrane fragmenty audio trafiają do gpt-transcribe w trakcie nagrania i po nim. Automatyczna analiza obejmuje też korektę tekstu. Powoduje to dodatkowe zużycie."
        }
        "Built-in rates" => "Stawki wbudowane",
        "USD/min per channel" => "USD/min na kanał",
        "Listed by provider" => "Na liście dostawcy",
        "Browse all provider models" => "Przeglądaj wszystkie modele dostawców",
        "Saved selection" => "Zapisany wybór",
        "Not listed by provider" => "Poza listą dostawcy",
        "Meeting analysis" => "Analiza rozmowy",
        "Hints, questions and summaries" => "Podpowiedzi, pytania i podsumowania",
        "Hints" => "Podpowiedzi",
        "Questions during and after meetings" => "Pytania podczas i po spotkaniu",
        "Set up API keys" => "Ustaw klucze API",
        "Spoken languages" => "Języki rozmowy",
        "Add automatically" => "Dodawaj automatycznie",
        "Manual only" => "Tylko ręcznie",
        "Mainly Polish with switches to English" => "Głównie po polsku, ze zmianami na angielski",
        "Find a language" => "Szukaj języka",
        "Search for a language, e.g. German or de" => "Szukaj języka, np. niemiecki lub de",
        "Vocabulary" => "Słownik pojęć",
        "New terms, e.g. Argo CD" => "Nowe pojęcia, np. Argo CD",
        "Add terms" => "Dodaj pojęcia",
        "Search vocabulary…" => "Szukaj w słowniku…",
        "Search vocabulary" => "Szukaj w słowniku",
        "Gemini transcription uses the first 1,000 terms added. The remaining terms stay in your vocabulary." => {
            "Transkrypcja Gemini korzysta z pierwszych 1000 dodanych pojęć. Pozostałe są nadal w słowniku."
        }
        "Show live costs and analysis lag" => "Pokazuj na żywo koszty i opóźnienie analizy",
        "On demand" => "Na żądanie",
        "Restore defaults" => "Przywróć domyślną instrukcję",
        "Use the latest question and answer in hints" => {
            "Uwzględniaj ostatnie pytanie i odpowiedź w podpowiedziach"
        }
        "Suggest follow-ups while listening" => "Podpowiadaj pytania także podczas słuchania",
        "Checks pending follow-ups and includes live captions with new turns." => {
            "Sprawdza oczekujące podpowiedzi i uwzględnia bieżące napisy przy nowych wypowiedziach."
        }
        "Reply in the language of the question. Start with a direct answer. Cite relevant statements and identify any missing facts needed to reach a conclusion." => {
            "Odpowiedz w języku pytania. Zacznij od konkretnej odpowiedzi. Przywołaj istotne wypowiedzi i zaznacz, czego brakuje do rozstrzygnięcia sprawy."
        }
        "Write in English. Group related observations under clear topic titles. Capture decisions, actions, owners, deadlines and open questions. Update earlier facts when someone confirms or corrects them." => {
            "Pisz po polsku. Grupuj powiązane obserwacje pod czytelnymi tytułami tematów. Zapisuj decyzje, zadania, osoby odpowiedzialne, terminy i otwarte pytania. Aktualizuj fakty, kiedy ktoś je potwierdzi lub skoryguje."
        }
        "Full notes" => "Pełna notatka",
        "Summarize when the meeting ends" => "Podsumuj przy zakończeniu spotkania",
        "Write in English. Lead with a concise overview, key decisions, assigned actions and test results. Group the supporting details by topic. Preserve technical terms, uncertainty, speakers and timestamps. Separate suggestions from commitments." => {
            "Pisz po polsku. Zacznij od krótkiego przeglądu, najważniejszych ustaleń, zadań i wyników testów. Szczegóły pogrupuj tematycznie. Zachowaj terminy techniczne, niepewność, mówców i czasy. Oddziel sugestie od zobowiązań."
        }
        "Back" => "Wróć",
        "Search or enter a model ID" => "Szukaj modelu lub wpisz ID",
        "Paused" => "Wstrzymano",
        "Recording" => "Nagrywanie",
        "No microphone signal yet. Check that your microphone is on." => {
            "Brak sygnału z mikrofonu. Sprawdź, czy mikrofon jest włączony."
        }
        "Loading meetings…" => "Ładowanie spotkań…",
        "Could not load meetings." => "Nie udało się wczytać spotkań.",
        "Recording. Transcription is starting…" => "Nagrywam. Uruchamiam transkrypcję…",
        "Your recordings and notes will appear here." => {
            "Tutaj znajdziesz swoje nagrania i notatki."
        }
        "Meeting" => "Spotkanie",
        "Finishing the save…" => "Kończę zapis spotkania…",
        "No transcript." => "Brak transkrypcji.",
        "No transcript. Find the recording in the meeting files." => {
            "Brak transkrypcji. Nagranie znajdziesz w plikach spotkania."
        }
        "No summary. Open the transcript." => "Brak podsumowania. Otwórz transkrypcję.",
        "AI summary · Minuta.md" => "Podsumowanie AI · Minuta.md",
        "Choose a model" => "Wybierz model",
        "manual" => "ręcznie",
        "Me / Others" => "Ja / Rozmówcy",
        "Waiting for the first turn…" => "Czekam na pierwszą wypowiedź…",
        "Choose an audio source." => "Wybierz źródło dźwięku.",
        "Listening for a useful moment to speak." => {
            "Czekam na moment, w którym warto zabrać głos."
        }
        "Select “Get hint” for a suggestion." => "Kliknij „Podpowiedz”, aby uzyskać sugestię.",
        "Decisions, tasks and open questions will appear here." => {
            "Tutaj zbiorę decyzje, zadania i otwarte pytania."
        }
        "Saving…" => "Zapisywanie…",
        "Enter a question." => "Wpisz pytanie.",
        "Wait for the first complete turn or add an image." => {
            "Poczekaj na pierwszą pełną wypowiedź lub dodaj zdjęcie."
        }
        "No meeting content. Add an image to your question." => {
            "Brak treści spotkania. Dodaj zdjęcie do pytania."
        }
        "rate unavailable" => "brak stawki",
        "Transcript segment" => "Część transkrypcji",
        "unpriced" => "brak wyceny",
        "Partial total" => "Suma częściowa",
        "Total ≈" => "Razem ≈",
        "API charges ≈" => "Opłaty API ≈",
        "Estimated total" => "Szacowana suma",
        "Thinking" => "Myślenie",
        "Cache hit" => "Trafienia w cache",
        "Cumulative rate" => "Łącznie na godzinę",
        "Partial estimated total" => "Szacowana suma częściowa",
        "Estimated live rate" => "Szacowany koszt na żywo",
        "Partial estimated live rate" => "Szacowany koszt na żywo (częściowo)",
        "Live LLM" => "LLM na żywo",
        "Other LLM" => "Pozostałe LLM",
        "Partial live rate" => "Koszt na żywo (częściowy)",
        "Live rate" => "Koszt na żywo",
        "Wait" => "Czekanie",
        "First text" => "Pierwszy tekst",
        "Total" => "Całość",
        "Last" => "Ostatnia",
        "Average" => "Średnia",
        "Samples: " => "Pomiary: ",
        "Longest time to first text" => "Najdłużej do pierwszego tekstu",
        "This meeting · " => "To spotkanie · ",
        " excluding pauses" => " bez pauz",
        "No model responses." => "Brak odpowiedzi modelu.",
        "Live questions" => "Pytania na żywo",
        "Post-meeting questions" => "Pytania po spotkaniu",
        "Token usage by task" => "Zużycie tokenów według zadań",
        "Input" => "Wejście",
        "Output" => "Wyjście",
        "Including cached" => "W tym z pamięci",
        "Including reasoning" => "W tym rozumowanie",
        "Hint cache" => "Cache podpowiedzi",
        "Topic cache" => "Cache tematów",
        "cached" => "z pamięci",
        "How costs are calculated" => "Jak obliczamy koszty",
        "API and ChatGPT plan" => "API i plan ChatGPT",
        "ChatGPT plan estimates use API rates. No extra charge." => {
            "Plan ChatGPT wyceniamy według stawek API, bez dodatkowych opłat."
        }
        "Astra after Stop" => "Astra po zatrzymaniu",
        "Includes Astra" => "W tym Astra",
        "Includes Astra after Stop" => "W tym Astra po zatrzymaniu",
        "Audio re-transcribed" => "Ponownie rozpoznane audio",
        " · phrases sent " => " · wysłane frazy ",
        " · empty results " => " · puste wyniki ",
        " · recovered from preview " => " · zachowane z podglądu ",
        "Segment " => "Część ",
        "Requests excluded due to missing usage or rates" => {
            "Wywołania pominięte z powodu braku danych lub stawek"
        }
        "Priced meetings: " => "Spotkania z wyceną: ",
        " of " => " z ",
        ". Older meetings without data are excluded." => ". Starsze spotkania bez danych pomijam.",
        "The total excludes unpriced items." => "W sumie pominięto pozycje bez wyceny.",
        "No cost data" => "Brak danych o kosztach",
        "Checking Teams…" => "Sprawdzam Teams…",
        "No visible Teams window" => "Brak widocznego okna Teams",
        "Open Teams for desktop and restore the meeting window." => {
            "Otwórz desktopowy Teams i przywróć okno rozmowy."
        }
        "Teams is visible, but no meeting was found" => "Widzę Teams, ale nie widzę rozmowy",
        "Check that the meeting window and Leave button are visible." => {
            "Sprawdź, czy widać okno spotkania z przyciskiem opuszczenia rozmowy."
        }
        "Transcript panel not found" => "Nie widzę panelu transkrypcji",
        "Choose “Show transcript” in the meeting window." => {
            "W oknie rozmowy wybierz „Pokaż transkrypcję”."
        }
        "Panel visible · no speech" => "Panel widoczny · brak wypowiedzi",
        "Wait for the first words to appear in the panel." => {
            "Poczekaj na pierwsze słowa w panelu."
        }
        "Panel visible · no match" => "Panel widoczny · brak przypisania",
        "Could not identify a name and a turn. Check that both are visible in Teams." => {
            "Nie udało się rozpoznać nazwiska i wypowiedzi. Sprawdź, czy widzisz oba w Teams."
        }
        "Panel visible · latest speaker" => "Panel widoczny · ostatni mówca",
        "Panel visible · no new speech" => "Panel widoczny · brak nowych wypowiedzi",
        "Latest entries below. Waiting for new data." => {
            "Ostatnie wpisy poniżej. Minuta czeka na świeże dane."
        }
        "Multiple panels open" => "Kilka otwartych paneli",
        "Leave the transcript visible in just one meeting." => {
            "Zostaw widoczny panel tylko w jednej rozmowie."
        }
        "UI Automation read error" => "Błąd odczytu UI Automation",
        "Check whether Teams is responding." => "Sprawdź, czy okno Teams odpowiada.",
        "Visible windows · " => "Widoczne okna · ",
        "Last change " => "Ostatnia zmiana ",
        " s ago · " => " s temu · ",
        "Read " => "Odczyt ",
        " s ago" => " s temu",
        "Waiting for Teams data." => "Czekam na dane z Teams.",
        "Match · " => "Dopasowanie · ",
        "No reliable match · Others" => "Brak pewnego dopasowania · Rozmówcy",
        "Now" => "Teraz",
        "Add to notes" => "Dodaj do notatki",
        "Remove from notes" => "Usuń z notatki",
        "Add question to notes" => "Dodaj pytanie do notatki",
        "Retry with image" => "Ponów ze zdjęciem",
        "Retry" => "Ponów",
        "Attach an image to your question, then select “Retry with image”." => {
            "Dołącz zdjęcie w polu pytania, a potem kliknij „Ponów ze zdjęciem”."
        }
        "Show second panel" => "Pokaż z powrotem drugi panel",
        "Preparing an answer…" => "Przygotowuję odpowiedź…",
        "no key" => "brak klucza",
        "Key for " => "Klucz ",
        "Saved in Windows." => "Zapisano w Windows.",
        "Saved key removed." => "Usunięto zapisany klucz.",
        "Remove" => "Usuń",
        "Choose an API account." => "Wybierz konto API.",
        "Loading models…" => "Pobieranie modeli…",
        "Choose analysis models." => "Wybierz modele analizy.",
        "Whisper files missing. Run whisper.ps1." => "Brak plików Whisper. Uruchom whisper.ps1.",
        "Missing API key · " => "Brak klucza API · ",
        " · local" => " · lokalnie",
        "Detect" => "Wykryj",
        " · Terms: " => " · Pojęcia: ",
        "Missing API key" => "Brak klucza API",
        "Whisper processes audio locally. " => "Whisper przetwarza audio lokalnie. ",
        "Audio is sent to " => "Dźwięk trafia do ",
        "Transcripts and prompts are sent to " => "Transkrypcja i prompty trafiają do ",
        "Full notes also include your own notes, vocabulary and selected questions or answers. " => {
            "Pełna notatka uwzględnia też Twoje notatki, słownik i zaznaczone pytania lub odpowiedzi. "
        }
        "API usage incurs charges. " => "API jest płatne. ",
        "Let participants know you are recording." => "Poinformuj uczestników o nagrywaniu.",
        "Disconnected device" => "Odłączone urządzenie",
        "Choose devices" => "Wybierz urządzenia",
        "Added " => "Dodano ",
        " · Undo" => " · Cofnij",
        "Add to vocabulary?" => "Dodać do słownika?",
        "Skip" => "Pomiń",
        "Vocabulary (+" => "Słownik (+",
        "Use custom ID · " => "Użyj własnego ID · ",
        "Could not read the Teams document." => "Nie można odczytać dokumentu Teams.",
        "No Teams turns found. Choose a timestamped DOCX, VTT or TXT export." => {
            "Nie znaleziono wypowiedzi Teams. Wybierz eksport DOCX, VTT lub TXT z czasami."
        }
        "Fill in speakers · " => "Uzupełnij mówców · ",
        "Transcribe again" => "Rozpoznaj ponownie",
        "Edit text" => "Edytuj tekst",
        "Turn text" => "Tekst wypowiedzi",
        "No turns in this view." => "Brak wypowiedzi w tym widoku.",
        "Private Q&A" => "Prywatne pytania i odpowiedzi",
        "Only you" => "Tylko Ty",
        "Show earlier exchanges" => "Pokaż wcześniejsze pytania",
        "Hide earlier exchanges" => "Ukryj wcześniejsze pytania",
        "You · Written question" => "Ty · Pytanie pisemne",
        "Minuta · AI answer" => "Minuta · Odpowiedź AI",
        "Ask a follow-up" => "Dopytaj",
        "See updated hint" => "Zobacz podpowiedź",
        "Pending" => "Oczekujące",
        "Unaddressed" => "Nieporuszone",
        "Previous hint" => "Poprzednia podpowiedź",
        "Marked addressed" => "Oznaczono jako omówione",
        "Show as hint" => "Pokaż jako podpowiedź",
        "Partial" => "Częściowo",
        "Still open" => "Do wyjaśnienia",
        "Discussion history" => "Historia dyskusji",
        "Hide history" => "Ukryj historię",
        "Pause timers" => "Wstrzymaj odliczanie",
        "Resume timers" => "Wznów odliczanie",
        "Updated" => "Zmieniono",
        "Based on your private Q&A" => "Na podstawie prywatnych pytań",
        "Hide previous hint" => "Ukryj poprzednią podpowiedź",
        "Compare previous hint" => "Porównaj z poprzednią podpowiedzią",
        "Addressed" => "Omówione",
        "Time out" => "Odłóż",
        "Open" => "Do dopytania",
        "Covered" => "Omówione",
        "Choose TXT, MD or CSV." => "Wybierz TXT, MD lub CSV.",
        "No readable text." => "Brak czytelnego tekstu.",
        "Detach" => "Odłącz",
        "Download " => "Pobierz ",
        "Available " => "Dostępna ",
        "You’re up to date. Minuta checks GitHub at startup and every 6 hours." => {
            "Masz aktualną wersję. Minuta sprawdza GitHuba przy uruchomieniu i co 6 godzin."
        }
        "unconfirmed" => "niepotwierdzone",
        "unexpected script" => "alfabet",
        "missing text" => "brak tekstu",
        "short result" => "krótki wynik",
        "Interface language" => "Język interfejsu",
        "What would you like to ask? You can also paste a screenshot." => {
            "O co chcesz zapytać? Możesz też wkleić zrzut ekranu."
        }
        _ => key,
    }
}

#[cfg(test)]
mod tests {
    use super::t;
    #[test]
    fn topic_tabs_keep_their_short_label() {
        for (language, tab, added) in [
            ("en", "Topics", "Added automatically"),
            ("pl", "Tematy", "Dodano automatycznie"),
        ] {
            crate::i18n::set_ui_language(language);
            assert_eq!(t("Topics"), tab);
            assert_ne!(t("Topics & transcript corrections"), tab);
            assert_eq!(t("Added automatically"), added);
        }
    }
}
