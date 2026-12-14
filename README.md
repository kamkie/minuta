# Minuta

Asystent spotkań na Windows x64, napisany w Tauri 2 i Rust. Wyświetla napisy podczas rozmowy, podpowiada odpowiedzi i aktualizuje listę ustaleń. Działa z dźwiękiem Teams i innych aplikacji.

## Pierwsze spotkanie

1. Otwórz `dist/Minuta.exe` i wybierz konto w prawym górnym rogu. Konto prywatne używa `OPENAI_API_KEY_PERSONAL`, służbowe używa `OPENAI_API_KEY_WORK`. Minuta odczytuje klucz ze środowiska procesu Windows. Po zmianie zmiennych uruchom ją ponownie.
2. Wybierz mikrofon i wyjście dźwięku używane w Teams. WASAPI przechwytuje wszystkie aplikacje grające na wybranym wyjściu. Przy słuchawkach głos z komputera rzadziej wraca przez mikrofon.
3. W **Modele i języki** wpisz języki po przecinku, np. `pl, en, de`. Podaj słownik nazw i kontekst rozmowy. Domyślny `gpt-live-transcribe` zwraca tekst w trakcie wypowiedzi. `gpt-transcribe` przetwarza kolejne zamknięte frazy. Modele do analizy można wpisać osobno. Domyślnie oba pola mają wartość `gpt-5.4-mini`.
4. W **Prompty i częstotliwość** ustaw rolę asystenta i format podsumowania. Możesz je zmieniać również w trakcie rozmowy. Domyślne odstępy po pierwszej analizie to 15 sekund dla podpowiedzi i 45 sekund dla podsumowania. Automatyczna analiza czeka na nowe wypowiedzi. Wybór **Na żądanie** wyłącza ją dla danej funkcji.
5. Poinformuj uczestników o nagraniu. Kliknij **Rozpocznij nagrywanie**. Przyciski **Podpowiedz** i **Odśwież** wymuszają analizę ostatnich pełnych wypowiedzi. W polu **Zapytaj** zadaj własne pytanie.

## Dane i działanie

Wybrane źródła audio trafiają osobnymi połączeniami do [OpenAI Realtime](https://developers.openai.com/api/docs/guides/realtime-transcription). Etykieta **Ja** oznacza mikrofon, **Rozmówcy** oznacza wybrane wyjście Windows. Minuta nie pobiera listy osób z Teams.

[Responses API](https://developers.openai.com/api/reference/resources/responses/methods/create) otrzymuje prompt, opcjonalne pytanie, poprzednie ustalenia i ostatni fragment transkrypcji. Dla podpowiedzi to do 6 kB, dla podsumowania do 24 kB, dla pytań do 48 kB. Ustawienie `store` ma wartość `false`. Wywołania obciążają wybrane konto API.

**Folder spotkań** otwiera `%LOCALAPPDATA%/io.github.kamkie.minuta/Spotkania`. Każde spotkanie ma własne pliki z nagraniem WAV, metadanymi, transkrypcją, wygenerowanym skrótem i dokumentem `Minuta.md`. Ręczne notatki pozostają lokalne. W razie utraty łączności nagrywanie trwa, a transkrypcja może zawierać przerwę. Ustawienia i prompty są pamiętane w lokalnym profilu WebView2.

## Budowanie i testy

Windows x64, Rust stable MSVC, Visual Studio Build Tools z C++ i Windows SDK, WebView2 oraz PowerShell 7. Node i Playwright służą do testowania interfejsu.

```powershell
./prepare.ps1
cargo test --locked --release
cargo clippy --locked --release --all-targets -- -D warnings
npm ci
npx playwright install chromium
npm test
```

Testy korzystają z lokalnego serwera WebSocket, syntetycznych próbek i symulacji komunikacji Tauri. Nie wymagają konta API ani dostępu do mikrofonu.
