# Minuta

Asystent spotkań na Windows x64, napisany w Tauri 2 i Rust. Wyświetla napisy podczas rozmowy, podpowiada odpowiedzi i aktualizuje listę ustaleń. Działa z dźwiękiem Teams i innych aplikacji.

## Pierwsze spotkanie

1. Otwórz plik EXE z folderu `dist`. Po aktualizacji zamknij poprzednią wersję. Minuta działa w jednej instancji.
2. W **Ustawienia → Modele** wybierz profil, model transkrypcji i modele analizy. Przełącznik obok ustawień zmienia motyw.
3. W **Dźwięk** wybierz mikrofony i wyjścia, na których słychać rozmówców. Przycisk **Zastosuj** przełącza zestaw również w trakcie spotkania. WASAPI przechwytuje wszystkie aplikacje grające na wybranych wyjściach. Domyślne urządzenie wybrane też z nazwy liczy się w miksie raz. Użycie słuchawek ogranicza echo.
4. W **Ustawienia → Języki i słownik** wyszukaj języki po polsku, angielsku lub kodzie. Dodaj nazwy produktów i skróty. Wpisy oddzielaj przecinkami. Początkowa para to polski i angielski.
5. Poinformuj uczestników o nagraniu. Wybierz **Rozpocznij nagrywanie**. Przyciski **Podpowiedz** i **Odśwież** inicjują analizę ostatnich pełnych wypowiedzi. W polu **Zapytaj** zadaj własne pytanie.

## Mówcy z Teams

**Test Teams** w lewym panelu działa bez klucza API i bez nagrania. Otwórz transkrypcję w aplikacji Teams. Sprawdź stan okna, panelu i czas ostatniej zmiany. Porównaj maksymalnie sześć ostatnich wpisów z widokiem w Teams. Wpisz fragment wypowiedzi, by sprawdzić ten sam algorytm dopasowania mówcy, który działa podczas nagrywania. Ostatnie nazwisko pochodzi z panelu i może pojawić się z opóźnieniem. Po 15 sekundach bez zmian wpisy są oznaczone jako nieaktualne. Zamknięcie testu zatrzymuje odczyt i usuwa podgląd.

W desktopowym Teams otwórz panel transkrypcji podczas rozmowy. Minuta próbuje odczytać ostatnie widoczne wpisy przez Windows UI Automation. Rozpoznaje polskie i angielskie etykiety okna rozmowy. Wskaźnik Teams pokazuje ostatniego mówcę z panelu. Aplikacja porównuje lokalnie słowa ostatnich wypowiedzi z panelem i uzupełnia nazwę w pasujących fragmentach. Nazwy trafiają też do podsumowania i historii.

Domyślne etykiety to **Ja** dla mikrofonów i **Rozmówcy** dla wyjść. Zostają przy zdaniach krótkich lub niejednoznacznych, po zamknięciu panelu, przy zminimalizowanym Teams i gdy Windows nie udostępnia tekstu. Nazwy przypisane wcześniej pozostają w zapisie. W ustawieniach modeli możesz wyłączyć odczyt Teams.

## Uczenie słownika i języków

Minuta lokalnie analizuje pełne wypowiedzi. Rozpoznaje języki na podstawie tekstu i dostępnych metadanych od dostawcy. Wyszukuje również nazwy techniczne, skróty i pisownię mieszaną. Dla każdej listy możesz wybrać tryb **Dodawaj automatycznie**, **Proponuj** albo **Tylko ręcznie**. W pierwszym trybie powtarzające się wiarygodne rozpoznania z co najmniej dwóch różnych wypowiedzi są dopisywane automatycznie. Możesz je cofnąć i zaakceptować lub odrzucić pozostałe propozycje.

Lista działa w bieżącym spotkaniu i jest zapamiętywana w profilu WebView2. OpenAI otrzymuje aktualizację po frazie, Gemini wznawia połączenie z nową konfiguracją, a Whisper używa zmian przy kolejnym rozpoznaniu. Krótkie wypowiedzi i zmiany języka w środku zdania mogą pozostać niewykryte.

## Modele i klucze

| Funkcja | Wybór |
| --- | --- |
| Transkrypcja na żywo z częściowymi napisami | [OpenAI gpt-live-transcribe](https://developers.openai.com/api/docs/guides/realtime-transcription), [Gemini Transcribe Live 1](https://aistudio.google.com/docs/live-api/live-transcribe) |
| Transkrypcja po kolejnych frazach | OpenAI gpt-transcribe, lokalny [whisper.cpp](https://github.com/ggml-org/whisper.cpp) |
| Podpowiedzi, pytania i podsumowania | [OpenAI Responses](https://developers.openai.com/api/reference/resources/responses/methods/create), [Gemini](https://aistudio.google.com/api-reference/generate-content/generate-content), [Claude Messages](https://platform.claude.com/docs/en/api/messages/create) |

Kliknij model podpowiedzi lub podsumowań, aby otworzyć katalog. Każde pole ma niezależny wybór dla każdego profilu. Przy pierwszym uruchomieniu Minuta może podpowiedzieć szybki model z listy otrzymanej z API. Zapisane wcześniej identyfikatory pozostają bez zmian. Wyszukiwarka przyjmuje też własny identyfikator. Prefiks `gemini-` wybiera Google, `claude-` wybiera Anthropic. Pozostałe identyfikatory dotyczą OpenAI.

Przy włączonej analizie Minuta pobiera w tle katalogi modeli tekstowych z API dostawców skonfigurowanych dla aktywnego profilu. Robi to po uruchomieniu, pierwszym wyborze profilu, zmianie klucza oraz co godzinę poza nagrywaniem. Wyniki są przechowywane oddzielnie dla każdego profilu i dostawcy. Jeśli odczyt się nie uda, widać błąd i datę ostatniej zachowanej listy. Przycisk **Odśwież** pozwala ponowić pobieranie. Lista nie gwarantuje uprawnień do generowania. Pobranie katalogu nie wysyła dźwięku ani treści spotkania.

W **Prompty** zmienisz instrukcje i częstotliwość podczas rozmowy. Automatyczna analiza czeka na nowe wypowiedzi. Po pierwszej analizie domyślne odstępy to 15 sekund dla podpowiedzi i 45 sekund dla podsumowania.

W **Ustawienia → Klucze API** wpisz klucz dostawcy do profilu prywatnego lub służbowego. Zapisany klucz znajduje się w Menedżerze poświadczeń Windows pod nazwą `Minuta/<dostawca>/<profil>`. Ma pierwszeństwo przed zmiennymi środowiskowymi `OPENAI_API_KEY`, `GEMINI_API_KEY`, `ANTHROPIC_API_KEY` z końcówką `_PERSONAL` lub `_WORK`. Dla prywatnych Gemini i Claude działają również zmienne bez końcówki. Usunięcie klucza z ustawień pozostawia zmienne środowiskowe bez zmian.

## Koszty API

Pasek podczas rozmowy i w historii pokazuje szacunek w USD. Kliknięcie odsłania czas wysłanego audio, liczbę wywołań, modele i tokeny dla podpowiedzi, pytań i podsumowań. Panel **Koszty API** sumuje spotkania z danego miesiąca lub całej historii. Starsze spotkania bez danych są pomijane. Zestawienie każdego nowego spotkania trafia do `costs.json` i `Minuta.md`.

Koszt transkrypcji opiera się na czasie próbek wysłanych do API. Strumienie mikrofonów i dźwięku komputera są liczone osobno. Stawki za minutę to 0,017 USD dla [GPT Live Transcribe](https://developers.openai.com/api/docs/models/gpt-live-transcribe), 0,0045 USD dla [GPT Transcribe](https://developers.openai.com/api/docs/models/gpt-transcribe) oraz średnio 0,0064 USD dla [Gemini Transcribe Live](https://aistudio.google.com/docs/pricing#gemini-transcribe-live-1). Lokalny Whisper kosztuje 0 USD w API.

Analiza korzysta z raportów zużycia z odpowiedzi i standardowych cenników [OpenAI](https://developers.openai.com/api/docs/pricing), [Google](https://aistudio.google.com/docs/pricing) i [Anthropic](https://platform.claude.com/docs/en/about-claude/pricing) z 14.12.2026. Przy nieznanej stawce lub braku tokenów widoczna jest suma częściowa. Szacunki nie uwzględniają podatków, rabatów, darmowych limitów i żądań bez odpowiedzi serwera.

## Dane

Dostawca transkrypcji w chmurze otrzymuje dźwięk w dwóch grupach, języki i słownik. Dostawca analizy otrzymuje fragment transkrypcji z etykietami mówców, prompt, pytanie i dotychczasowe ustalenia. Wywołania obciążają wybrane konto API. Do pracy lokalnej wybierz **Whisper** i wyłącz analizę. Whisper może mieć większe opóźnienie i trudniej radzić sobie z mieszaniem języków.

**Folder spotkań** otwiera `%LOCALAPPDATA%/io.github.kamkie.minuta/Spotkania`. Każde spotkanie ma nagranie WAV, metadane, transkrypcję i dokument `Minuta.md`. Po wygenerowaniu skrótu powstaje również `summary.md`. Ręczne notatki pozostają lokalne. Przy utracie połączenia zapis WAV trwa, a transkrypcja może zawierać przerwę.

## Budowanie i testy

Windows x64, Rust stable MSVC, Visual Studio Build Tools z C++ i Windows SDK, WebView2 oraz PowerShell 7. Node i Playwright służą do testowania interfejsu.

```powershell
./prepare.ps1 -WithWhisper
cargo test --locked --release
cargo clippy --locked --release --all-targets -- -D warnings
./tests/speech.ps1
npm ci
npx playwright install chromium
npm test
```

Flaga `-WithWhisper` pobiera binaria whisper.cpp i model small q5_1 z weryfikacją SHA-256. Można je dodać później przez `./whisper.ps1`. Przy przenoszeniu programu zachowaj katalog `whisper` obok EXE. Test polskiej mowy wymaga głosu SAPI w Windows. Test UI Automation otwiera syntetyczny panel Win32. Testy korzystają z lokalnych serwerów i symulacji komunikacji z dostawcami.
