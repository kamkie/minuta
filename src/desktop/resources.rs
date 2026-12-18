//! Native UI strings and monochrome paths used by GPUI.

pub(super) fn prompt(key: &str) -> &'static str {
    t(match key {
        "ask_prompt" => {
            "Reply in the language of the question. Start with a direct answer. Cite relevant statements and identify any missing facts needed to reach a conclusion."
        }
        "summary_prompt" => {
            "Write in English, preserving technical terms. List decisions, tasks with owners and deadlines, and open questions as bullet points. Omit empty sections."
        }
        "hint_prompt" => {
            "Give concise, distinct suggestions I can say directly. Prioritize a reply, then gaps and useful follow-ups."
        }
        "final_prompt" => {
            "Write full meeting notes in English, preserving the original technical terms. Start with a brief summary. Cover key topics, decisions and their rationale. Distinguish proposals from agreements. List tasks with owners and deadlines when given, plus open questions. Incorporate later corrections. Include speakers and timestamps for key decisions."
        }
        _ => "",
    })
}

macro_rules! svg {
    ($path:literal) => {concat!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="white" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">"#, $path, "</svg>")};
}
pub(super) fn icon_svg(key: &str) -> &'static str {
    match key {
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
        "wave" => svg!(r#"<path d="M3 10v4m4-8v12m5-15v18m5-14v10m4-7v4"/>"#),
        "folder" => svg!(
            r#"<path d="M2 7V5a1 1 0 011-1h6l3 3h8a2 2 0 012 2v9a2 2 0 01-2 2H4a2 2 0 01-2-2V7zm0 3h20"/>"#
        ),
        "mic" => svg!(
            r#"<rect x="9" y="2" width="6" height="13" rx="3"/><path d="M5 10v2a7 7 0 0014 0v-2m-7 9v3"/>"#
        ),
        "toolNotes" | "historyQA" => svg!(r#"<path d="M13 4H4v16h16v-9M9 15l1-4L19 2l3 3-9 9Z"/>"#),
        "toolQA" => svg!(
            r#"<path d="M5 4h14q2 0 2 2v10q0 2-2 2H9l-6 4V6q0-2 2-2ZM9.5 9a2.5 2.5 0 1 1 4 2L12 12.5M12 15v.1"/>"#
        ),
        "toolHint" => svg!(r#"<path d="M9 17c0-4-4-4-4-9a7 7 0 0 1 14 0c0 5-4 5-4 9ZM10 21h4"/>"#),
        "toolSummary" => svg!(r#"<path d="m3 6 2 2 4-5M12 6h9M3 13l2 2 4-5M12 13h9M4 20h17"/>"#),
        "toolTopics" => svg!(r#"<path d="M9 5H5v16h14V5h-4M9 3h6v4H9zM8 12l2 2 5-5M8 17h8"/>"#),
        "toolModels" => svg!(r#"<path d="m2 7 10-5 10 5-10 5ZM2 12l10 5 10-5M2 17l10 5 10-5"/>"#),
        "toolTerms" => svg!(
            r#"<path d="M12 6q-5-3-10-2v15q5-1 10 2 5-3 10-2V4q-5-1-10 2Zm0 0v15M5 9l4 1M5 13l4 1"/>"#
        ),
        "toolPrompts" | "editPrompts" => svg!(r#"<path d="M3 5h18v14H3ZM7 9l3 3-3 3m6 0h4"/>"#),
        "toolCosts" | "spending" => svg!(r#"<path d="M3 3v18h18M8 16v-4m5 4V5m5 11V8"/>"#),
        "toolKeys" | "menuKeys" => {
            svg!(r#"<circle cx="7" cy="15" r="5"/><path d="m11 11 9-9m-4 4 3 3m-6 0 3 3"/>"#)
        }
        "testTeams" => svg!(r#"<path d="M2 12h4l3-9 5 18 3-9h5"/>"#),
        "updates" => {
            svg!(r#"<path d="M12 3v12m-5-5 5 5 5-5M4 15v4a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-4"/>"#)
        }
        "toggleMeetings" => svg!(
            r#"<rect x="2.5" y="4" width="19" height="16" rx="3"/><path d="M9 4v16M5 8h1m-1 4h1"/>"#
        ),
        "toggleMetrics" => svg!(r#"<path d="M2 12h5l3-9 4 18 3-9h5"/>"#),
        "settings" => svg!(
            r#"<path d="M3 7h3m5 0h10M3 17h9m5 0h4"/><circle cx="8.5" cy="7" r="2.5"/><circle cx="14.5" cy="17" r="2.5"/>"#
        ),
        "themeLight" => svg!(
            r#"<circle cx="12" cy="12" r="4"/><path d="M12 2v2m0 16v2M2 12h2m16 0h2M5 5l1.5 1.5m11 11L19 19M5 19l1.5-1.5m11-11L19 5"/>"#
        ),
        "themeDark" => svg!(r#"<path d="M20 15A9 9 0 0 1 9 4a9 9 0 1 0 11 11Z"/>"#),
        "languageQuick" => svg!(
            r#"<circle cx="12" cy="12" r="9"/><ellipse cx="12" cy="12" rx="4" ry="9"/><path d="M3 12h18"/>"#
        ),
        "hintHistory" => svg!(r#"<path d="M3 4v6h6M3 10a9 9 0 1 1 1 7M12 7v5l4 2"/>"#),
        "rename" => svg!(r#"<path d="m15 6 3 3M5 15 17 3l4 4L9 19l-5 1Z"/>"#),
        "suggestTitle" => svg!(
            r#"<path d="m10 5 2.5 6L19 13l-6.5 2.5L10 22l-2.5-6.5L1 13l6.5-2ZM19 2v6m-3-3h6"/>"#
        ),
        "resume" => svg!(r#"<path d="M7 4v16l13-8Z"/>"#),
        _ => "",
    }
}

pub(super) fn t(key: &'static str) -> &'static str {
    if crate::i18n::current() == crate::i18n::Language::English {
        return key;
    }
    match key {
        "My notes" => "Moje notatki",
        "Questions" => "Pytania",
        "Hint" => "Podpowiedź",
        "Live notes" => "Notatka na żywo",
        "Give concise, distinct suggestions I can say directly. Prioritize a reply, then gaps and useful follow-ups." => {
            "Zaproponuj różne, krótkie wypowiedzi. Najpierw daj konkretną odpowiedź, potem wskaż luki i zaproponuj, o co dopytać."
        }
        "Analysis reads new turns before hints. Both models incur charges. On demand runs both manually." => {
            "Analiza uwzględnia nowe wypowiedzi przed podpowiedziami. Oba modele są płatne. Tryb ręczny uruchamia oba na żądanie."
        }
        "Topics" => "Tematy",
        "Conversation analysis" => "Analiza rozmowy",
        "Meeting goal" => "Cel spotkania",
        "Follow the conversation" => "Na podstawie rozmowy",
        "Change" => "Zmień",
        "Done" => "Gotowe",
        "＋ Add topic" => "＋ Dodaj temat",
        "Later" => "Na później",
        "Reopen" => "Otwórz ponownie",
        "Bring back" => "Wróć do wątku",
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
        "API keys" => "Klucze API",
        "New meeting" => "Nowe spotkanie",
        "Test Teams" => "Test Teams",
        "Recent meetings" => "Ostatnie spotkania",
        "API costs" => "Koszty API",
        "Meetings folder" => "Folder spotkań",
        "Updates" => "Aktualizacje",
        "Meeting list" => "Lista spotkań",
        "Ask a question" => "Napisz pytanie",
        "Metrics" => "Metryki",
        "Settings" => "Ustawienia",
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
        "Resume" => "Wznów",
        "Notes" => "Notatka",
        "Transcript" => "Transkrypcja",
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
        "Estimates use the rates available at the time of each request. Discounts, taxes and free allowances are excluded. Microphone and computer audio are billed separately. Gemini transcription uses an average rate." => {
            "Szacunki wykorzystują stawki dostępne w chwili każdego wywołania. Nie uwzględniają rabatów, podatków ani darmowych limitów. Mikrofon i dźwięk komputera są rozliczane osobno. Transkrypcja Gemini korzysta ze stawki uśrednionej."
        }
        "Select one or more devices. Minuta mixes each group into one channel." => {
            "Możesz zaznaczyć kilka urządzeń. Źródła w każdej grupie są miksowane do jednego kanału."
        }
        "Microphones · Me" => "Mikrofony · Ja",
        "Computer audio · Others" => "Dźwięk komputera · Rozmówcy",
        "Select the output used by Teams. All sounds on the selected outputs will be recorded." => {
            "Wybierz wyjście używane w Teams. Do nagrania trafią wszystkie dźwięki z zaznaczonych wyjść."
        }
        "Apply" => "Zastosuj",
        "API account" => "Konto API",
        "Choose an account" => "Wybierz konto",
        "Personal" => "Prywatne",
        "Work" => "Służbowe",
        "OpenAI · gpt-transcribe (per phrase)" => "OpenAI · gpt-transcribe (po frazie)",
        "Whisper · local, per phrase" => "Whisper · lokalnie, po frazie",
        "Latency" => "Opóźnienie",
        "Minimal" => "Minimalne",
        "Low" => "Małe",
        "Medium" => "Średnie",
        "High · more context" => "Duże · więcej kontekstu",
        "Highest" => "Największe",
        "For multilingual meetings, start with medium latency. Higher latency gives the model more context before it displays text." => {
            "Przy zmianach języka zacznij od średniego opóźnienia. Większe daje modelowi więcej kontekstu przed wyświetleniem tekstu."
        }
        "Meeting context" => "Kontekst tego spotkania",
        "Topic, projects, names…" => "Temat spotkania, projekty, imiona…",
        "Detect quiet speech" => "Wykrywaj cichą mowę",
        "Speaker names from the Teams transcript" => "Nazwy mówców z panelu transkrypcji Teams",
        "Open the transcript in Teams to match names to speech." => {
            "Otwórz transkrypcję w Teams, aby dopasować nazwiska do wypowiedzi."
        }
        "Local speaker detection · pyannote" => "Lokalne rozpoznawanie mówców · pyannote",
        "Numbers voices in computer audio after a few seconds. Teams names and manual edits take priority." => {
            "Po kilku sekundach nadaje numery mówcom w dźwięku z komputera. Nazwy z Teams i ręczne poprawki mają pierwszeństwo."
        }
        "Run pyannote.ps1 to install speaker detection, then restart Minuta." => {
            "Uruchom pyannote.ps1, aby zainstalować rozpoznawanie mówców, a następnie uruchom Minutę ponownie."
        }
        "Starting pyannote…" => "Uruchamiam pyannote…",
        "pyannote unavailable" => "pyannote niedostępne",
        "One-on-one" => "Rozmowa 1:1",
        "Remote speaker" => "Rozmówca z komputera",
        "Detect from Teams" => "Wykryj z Teams",
        "Repair transcript before generating notes" => "Popraw transkrypcję przed notatką",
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
        "Final summary" => "Podsumowanie końcowe",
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
        "Show live costs, response times and audio levels" => {
            "Pokazuj na żywo koszty, czasy i poziomy dźwięku"
        }
        "Frequency" => "Częstotliwość",
        "On demand" => "Na żądanie",
        "Restore defaults" => "Przywróć domyślną instrukcję",
        "Use the latest question and answer in hints" => {
            "Uwzględniaj ostatnie pytanie i odpowiedź w podpowiedziach"
        }
        "Suggest follow-ups while listening" => "Podpowiadaj pytania także podczas słuchania",
        "Uses live captions during long turns. Additional hints can increase API costs." => {
            "Korzysta z bieżących napisów podczas długich wypowiedzi. Dodatkowe podpowiedzi mogą zwiększyć koszty API."
        }
        "Reply in the language of the question. Start with a direct answer. Cite relevant statements and identify any missing facts needed to reach a conclusion." => {
            "Odpowiedz w języku pytania. Zacznij od konkretnej odpowiedzi. Przywołaj istotne wypowiedzi i zaznacz, czego brakuje do rozstrzygnięcia sprawy."
        }
        "Write in English, preserving technical terms. List decisions, tasks with owners and deadlines, and open questions as bullet points. Omit empty sections." => {
            "Pisz po polsku, zachowując angielskie terminy techniczne. Wypunktuj ustalenia, zadania z właścicielami i terminami oraz otwarte pytania. Pomiń puste sekcje."
        }
        "Full notes" => "Pełna notatka",
        "Summarize when the meeting ends" => "Podsumuj przy zakończeniu spotkania",
        "Write full meeting notes in English, preserving the original technical terms. Start with a brief summary. Cover key topics, decisions and their rationale. Distinguish proposals from agreements. List tasks with owners and deadlines when given, plus open questions. Incorporate later corrections. Include speakers and timestamps for key decisions." => {
            "Przygotuj pełną notatkę po polsku, zachowując oryginalne terminy techniczne. Zacznij od krótkiego podsumowania. Opisz najważniejsze tematy, decyzje i ich uzasadnienie. Oddziel propozycje od ustaleń. Wypisz zadania z osobami i terminami, jeśli je podano, oraz otwarte pytania. Uwzględnij późniejsze korekty. Przy kluczowych ustaleniach podaj mówcę i czas wypowiedzi."
        }
        "Back" => "Wróć",
        "Search or enter a model ID" => "Szukaj modelu lub wpisz ID",
        "Paused" => "Wstrzymano",
        "Recording" => "Nagrywanie",
        "Your recordings and notes will appear here." => {
            "Tutaj znajdziesz swoje nagrania i notatki."
        }
        "Meeting saved" => "Spotkanie zapisane",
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
        "Partial rate" => "Stawka częściowa",
        "Average" => "Średnio",
        "Wait" => "Czekanie",
        "First text" => "Pierwszy tekst",
        "Total" => "Całość",
        "Last" => "Ostatnia",
        "Average time" => "Średnia",
        "Samples: " => "Pomiary: ",
        " · Longest time to first text: " => " · Najdłużej do pierwszego tekstu: ",
        "This meeting · " => "To spotkanie · ",
        " excluding pauses" => " bez pauz",
        "No model responses." => "Brak odpowiedzi modelu.",
        "Live questions" => "Pytania na żywo",
        "Post-meeting questions" => "Pytania po spotkaniu",
        "Input tokens " => "Tokeny wejścia ",
        " (including cached " => " (w tym z pamięci ",
        ") · output " => ") · wyjścia ",
        " (including reasoning " => " (w tym rozumowanie ",
        "Including repair · gpt-transcribe · " => "W tym korekta · gpt-transcribe · ",
        " · phrases sent " => " · wysłane frazy ",
        " · empty results " => " · puste wyniki ",
        " · recovered from preview " => " · zachowane z podglądu ",
        "Segment " => "Część ",
        "No usage or rate data for " => "Brak danych o zużyciu lub stawki dla ",
        " requests. They are excluded from the total." => " wywołań. Suma ich nie obejmuje.",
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
        "Hide questions" => "Schowaj pytania",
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
        "Device disconnected. Choose available sources." => {
            "Urządzenie odłączone. Wybierz dostępne źródła."
        }
        "Choose at least one device." => "Wybierz przynajmniej jedno urządzenie.",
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
