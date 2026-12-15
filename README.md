# Minuta

Asystent spotkań na Windows x64, napisany w Tauri 2 i Rust. Wyświetla napisy podczas rozmowy, podpowiada odpowiedzi i aktualizuje listę ustaleń. Działa z dźwiękiem Teams i innych aplikacji.

## Pierwsze spotkanie

1. Pobierz EXE z [najnowszego wydania](https://github.com/kamkie/minuta/releases/latest) lub otwórz plik z folderu `dist`. Minuta działa w jednej instancji.
2. W **Modele i konto** wybierz profil, model transkrypcji i modele analizy. Ikony słońca i księżyca obok ustawień zmieniają motyw.
3. W **Dźwięk** wybierz mikrofony i wyjścia, na których słychać rozmówców. Przycisk **Zastosuj** przełącza zestaw również w trakcie spotkania. WASAPI przechwytuje wszystkie aplikacje grające na wybranych wyjściach. Domyślne urządzenie wybrane też z nazwy liczy się w miksie raz. Użycie słuchawek ogranicza echo.
4. W **Języki i słownik** wyszukaj języki po polsku, angielsku lub kodzie. Dodaj nazwy produktów i skróty. Wpisy oddzielaj przecinkami. Początkowa para to polski i angielski.
5. Poinformuj uczestników o nagraniu. Wybierz **Rozpocznij nagrywanie**. Przyciski **Podpowiedz** i **Odśwież** inicjują analizę ostatnich pełnych wypowiedzi. **Napisz pytanie** otwiera panel pytań.

Między podpowiedzią a notatką na żywo znajduje się uchwyt. Przeciągnij go albo użyj strzałek w górę i w dół po wybraniu go klawiszem Tab. Minuta zapamiętuje podział. Dwuklik przywraca 30% wysokości dla podpowiedzi i 70% dla notatki. W niskim oknie oba panele zachowują minimalną wysokość.

Po rozpoczęciu nagrania lista spotkań po lewej się zwija. Po prawej możesz mieć otwarte dwa panele. Ponowne kliknięcie ikony zamyka panel. **Ustawienia** chowają i przywracają zestaw paneli. Jeśli po jego schowaniu klikniesz ikonę narzędzia, otworzy się tylko wybrany panel. Ikona wykresu pokazuje koszty bieżącego lub wybranego spotkania, a **Koszty API** po lewej otwierają zestawienie zbiorcze.

## Aktualizacje

Od wersji 0.5.1 Minuta przy starcie i co 6 godzin sprawdza w tle najnowsze stabilne wydanie na GitHubie. Pomija okresowe sprawdzanie podczas nagrywania i zapisu. Zapytanie zawiera wersję aplikacji. Treść spotkań i klucze API pozostają poza zapytaniem.

Na dole listy spotkań wybierz **Aktualizacje** lub **Pobierz** z numerem nowej wersji. Możesz sprawdzić wydania ręcznie i otworzyć ich opis na GitHubie. Po zakończeniu spotkania wybierz **Aktualizuj i uruchom ponownie**. Restart zamknie niezapisane szkice.

Minuta pobierze EXE i porówna rozmiar oraz sumę SHA-256 z metadanymi pliku na GitHubie. Podmieni uruchomiony plik pod tą samą nazwą, nawet jeśli zawiera ona poprzedni numer wersji. Bieżącą wersję widać w tytule okna. Program zachowa kopię poprzedniego EXE obok aplikacji jako `Minuta-<wersja>-<identyfikator>.bak`. Aby do niej wrócić, zamknij Minutę i zmień rozszerzenie kopii na `.exe`. Zapisane spotkania, ustawienia i folder `whisper` pozostają na miejscu.

Jeśli używasz wersji 0.5.0 lub starszej albo folder aplikacji jest tylko do odczytu, pobierz nowe wydanie ręcznie i uruchom je po zamknięciu poprzedniej wersji.

## Cicha mowa i rozmowy wielojęzyczne

W **Modele i konto** opcja **Wykrywaj cichą mowę** dostosowuje próg do poziomu tła osobno dla każdego źródła OpenAI. Minuta przechowuje 350 ms przed początkiem frazy i czeka 650 ms na jej kontynuację, a przy krótkich wypowiedziach 850 ms. Wzmacnia cichy mikrofon do czterech razy w kopii wysyłanej do transkrypcji. Głośność lokalnego nagrania pozostaje bez zmian. Więcej wysłanego audio może podnieść koszt. Wyłączenie tej opcji przed nagraniem przywraca poprzedni próg i czasy.

Gdy na liście są polski i angielski, **Języki i słownik** pozwalają opisać rozmowę jako głównie polską z angielskimi wtrąceniami i pełnymi zdaniami. Oba języki pozostają w [konfiguracji OpenAI](https://developers.openai.com/api/docs/guides/realtime-transcription#add-transcription-context). Przy spotkaniach głównie po angielsku możesz wyłączyć tę sugestię również w trakcie nagrania. Jeśli szybkie napisy zawierają błędy, wypróbuj [średnie opóźnienie](https://developers.openai.com/api/docs/guides/realtime-transcription#tune-latency-and-accuracy).

W **Kosztach i czasach odpowiedzi** sekcja **Transkrypcja** pokazuje dla każdego źródła OpenAI liczbę wysłanych fraz i pustych wyników w ostatniej części spotkania. Gdy końcowy tekst jest pusty, a model zwrócił wcześniej słowa, Minuta zachowuje je z oznaczeniem `[niepotwierdzone]`. Pusty wynik może też odpowiadać szumowi.

## Mówcy z Teams

**Test Teams** w lewym panelu działa bez klucza API i bez nagrania. Otwórz transkrypcję w aplikacji Teams. Sprawdź stan okna, panelu i czas ostatniej zmiany. Porównaj maksymalnie sześć ostatnich wpisów z widokiem w Teams. Wpisz fragment wypowiedzi, by sprawdzić ten sam algorytm dopasowania mówcy, który działa podczas nagrywania. Ostatnie nazwisko pochodzi z panelu i może pojawić się z opóźnieniem. Po 15 sekundach bez zmian wpisy są oznaczone jako nieaktualne. Zamknięcie testu zatrzymuje odczyt i usuwa podgląd.

W desktopowym Teams otwórz panel transkrypcji podczas rozmowy. Minuta próbuje odczytać ostatnie widoczne wpisy przez Windows UI Automation. Rozpoznaje polskie i angielskie etykiety okna rozmowy. Wskaźnik Teams pokazuje ostatniego mówcę z panelu. Aplikacja porównuje lokalnie słowa ostatnich wypowiedzi z panelem i uzupełnia nazwę w pasujących fragmentach. Nazwy trafiają też do podsumowania i historii.

Domyślne etykiety to **Ja** dla mikrofonów i **Rozmówcy** dla wyjść. Jeśli Minuta dopasowała do dźwięku komputera jedną osobę, w oknie 15 sekund przed i po dopasowaniu może oznaczyć sąsiednią wypowiedź jako **Ewa (?)**. Znak zapytania oznacza przypuszczenie. Minuta potrzebuje aktywnego panelu z tą osobą, a pozostałe widoczne nazwisko musi pasować do mikrofonu. Rozpoznanie kilku zdalnych mówców w ostatnich 18 sekundach wyłącza przypuszczenia. Późniejsze dopasowanie słów może zastąpić przypuszczenie.

Kliknij podkreśloną nazwę lub **Rozmówcy** w transkrypcji na żywo albo w historii. Wpisz nazwę i wybierz **Zapisz**. Możesz też wybrać **Rozmówcy**, aby przywrócić etykietę ogólną. Korekta dotyczy jednej wypowiedzi i ma pierwszeństwo przed Teams. Po zapisaniu spotkania zmienia transkrypcję i jej kopię w Minuta.md. Wcześniejsze podsumowania i odpowiedzi pozostają bez zmian. W ustawieniach modeli możesz wyłączyć odczyt Teams.

## Kontrola jakości transkrypcji

W **Modele i konto** włącz **Rozmowa 1:1** przed rozmową. Wpisz nazwę osoby z komputera lub zostaw pole puste, aby rozpoznać ją z Teams. Po dopasowaniu Minuta uzupełni wcześniejsze fragmenty bieżącego nagrania. Po wykryciu trzeciej osoby lub kilku zdalnych mówców powróci do dopasowywania pojedynczych wypowiedzi. Ustawienie dotyczy jednej sesji. Możesz też kliknąć rozmówcę i zaznaczyć **Cały kanał komputera** podczas nagrania lub w historii. W historii zmiana obejmuje również poprzednie części spotkania. Ręczne korekty pojedynczych nazw mają pierwszeństwo.

Nowe pliki WAV mają dwa kanały (lewy mikrofon, prawy komputer) i zajmują około 346 MB na godzinę. `quality.json` zapisuje źródło, plik, czas początku i końca, aktywność mowy oraz tekst. Dla Gemini czasy są szacowane na podstawie odbioru napisów. Starsze nagrania mono zachowują wspólny dźwięk. Minuta szacuje przedziały z czasów w tekście i szuka dodatkowej mowy w długich przerwach.

Po zakończeniu nagrania OpenAI opcja **Popraw transkrypcję przed notatką** jest domyślnie włączona. Minuta sprawdza ostatnią część spotkania. Szuka nietypowego alfabetu, niepotwierdzonych i krótkich wyników oraz mowy bez tekstu. Wybrane fragmenty z zapasem do dwóch sekund po obu stronach, kontekst spotkania, poprzednia wypowiedź i słownik trafiają do OpenAI `gpt-transcribe` na wybranym koncie. Czas dodatkowego audio widać w kosztach. Pusty wynik lub nadal nieoczekiwany alfabet pozostawia tekst do sprawdzenia. Automatyczna korekta omija nagrania Whisper i Gemini.

W historii otwórz **Jakość**. Możesz poprawić wszystkie wskazane fragmenty, ponowić jedną wypowiedź przez OpenAI, edytować tekst lokalnie i cofnąć ostatnią operację jakości. Pierwszą wersję sprzed korekty zachowuje `transcript-original.txt`. Po zmianach możesz ponownie wygenerować pełną notatkę. Przy ustawionym polskim i angielskim nowe języki używające cyrylicy trafiają do sugestii również przy automatycznym uczeniu.

**Porównaj z Teams** czyta lokalnie DOCX, VTT lub TXT w formacie `[00:03:12] Imię: wypowiedź`. Minuta dopasowuje wspólne frazy i szacuje przesunięcie nagrań. **Uzupełnij mówców** stosuje dopasowane nazwy przy niepewnych etykietach. Możliwe braki są propozycjami. Sprawdź treść i czas przed dodaniem zdania, bo dłuższe akapity i błędy rozpoznawania mogą powodować różnice. Dodane zdania wchodzą do transkrypcji używanej przy kolejnej analizie.

W archiwach bez danych o korektach zmiana całego kanału uzupełnia tylko etykiety „Rozmówcy” i nazwy ze znakiem zapytania. Pozostałe nazwiska mogły być wpisane ręcznie.

## Uczenie słownika i języków

Konto prywatne, służbowe i tryb bez konta mają osobne słowniki i listy języków. Po aktualizacji wybierz właściwy profil i użyj przycisku **Przenieś poprzedni wspólny słownik i języki do tego profilu**. Import jest jednorazowy. Transkrypcja Gemini otrzymuje pierwsze 1000 pojęć w kolejności dodania.

W panelu **Języki i słownik** pojęcia są ułożone alfabetycznie. Wpisz fragment nazwy w polu **Szukaj w słowniku**. Wyszukiwarka pomija wielkość liter i polskie znaki, więc „lodz” znajdzie „Łódź”. Klawisz Esc czyści filtr. Filtrowanie zmienia tylko widok listy.

Minuta lokalnie analizuje pełne wypowiedzi. Rozpoznaje języki na podstawie tekstu i dostępnych metadanych od dostawcy. Wyszukuje również nazwy techniczne, skróty i pisownię mieszaną. Dla każdej listy możesz wybrać tryb **Dodawaj automatycznie**, **Proponuj** albo **Tylko ręcznie**. W pierwszym trybie powtarzające się wiarygodne rozpoznania z co najmniej dwóch różnych wypowiedzi są dopisywane automatycznie. Możesz je cofnąć i zaakceptować lub odrzucić pozostałe propozycje.

Lista działa w bieżącym spotkaniu i jest zapamiętywana w profilu WebView2. Pasek **Dodać do słownika?** pokazuje wykryte hasło. **Dodaj** zapisuje je, a **Pomiń** ukrywa propozycję do końca spotkania. OpenAI otrzymuje aktualizację po frazie. Gemini grupuje zmiany i czeka na zakończenie wypowiedzi, ciszę lub pauzę przed wznowieniem połączenia. Whisper używa zmian przy kolejnym rozpoznaniu. Krótkie wypowiedzi i zmiany języka w środku zdania mogą pozostać niewykryte.

## Modele i klucze

| Funkcja | Wybór |
| --- | --- |
| Transkrypcja na żywo z częściowymi napisami | [OpenAI gpt-live-transcribe](https://developers.openai.com/api/docs/guides/realtime-transcription), [Gemini Transcribe Live 1](https://aistudio.google.com/docs/live-api/live-transcribe) |
| Transkrypcja po kolejnych frazach | OpenAI gpt-transcribe, lokalny [whisper.cpp](https://github.com/ggml-org/whisper.cpp) |
| Podpowiedzi, pytania i podsumowania | [OpenAI Responses](https://developers.openai.com/api/reference/resources/responses/methods/create), [Gemini](https://aistudio.google.com/api-reference/generate-content/generate-content), [Claude Messages](https://platform.claude.com/docs/en/api/messages/create) |

W panelu **Modele i konto** wybierasz niezależnie cztery modele do podpowiedzi, pytań, notatki na żywo i podsumowania końcowego. Możesz je zmieniać również podczas nagrania. Pytania po spotkaniu korzystają z tego samego modelu co pytania na żywo. Każdy profil pamięta własne wybory. Po aktualizacji model pytań przejmuje poprzedni wybór dla podpowiedzi, a model końcowy poprzedni wybór dla podsumowań. Przy pierwszym uruchomieniu Minuta może podpowiedzieć szybki model z listy otrzymanej z API. Zapisane wcześniej identyfikatory pozostają bez zmian. Wyszukiwarka przyjmuje też własny identyfikator. Prefiks `gemini-` wybiera Google, `claude-` wybiera Anthropic. Pozostałe identyfikatory dotyczą OpenAI.

Przy włączonej analizie Minuta pobiera w tle katalogi modeli tekstowych z API dostawców skonfigurowanych dla aktywnego profilu. Robi to po uruchomieniu, pierwszym wyborze profilu, zmianie klucza oraz co godzinę poza nagrywaniem. Wyniki są przechowywane oddzielnie dla każdego profilu i dostawcy. Jeśli odczyt się nie uda, widać błąd i datę ostatniej zachowanej listy. Przycisk **Odśwież** pozwala ponowić pobieranie. Lista nie gwarantuje uprawnień do generowania. Pobranie katalogu nie wysyła dźwięku ani treści spotkania.

Pionowy pasek ikon po prawej otwiera panele obok rozmowy. Ponowne kliknięcie ikony zamyka jej panel. Jednocześnie możesz otworzyć dwa panele. Trzeci zastępuje najdawniej używany. Esc zamyka ostatnio używany panel. **Ustawienia** chowają lub przywracają całą kolumnę. Przy rozpoczęciu nagrywania lista spotkań po lewej zwija się. Przycisk w lewym górnym rogu ją przywraca.

Podczas nagrywania ikona ołówka otwiera **Moje notatki**. Ikony żarówki i listy zmieniają widoczność podpowiedzi i ustaleń. Częstotliwość analizy wybierasz w **Promptach**, w tym tryb **Na żądanie**.

Przeciągnij granicę między dwoma narzędziami w prawej kolumnie, aby zmienić ich wysokość. Dwuklik wyrównuje podział narzędzi. Lewa krawędź kolumny zmienia jej szerokość, którą Minuta pamięta między uruchomieniami. Dwuklik przywraca szerokość domyślną. Możesz też wybrać granicę klawiszem Tab i użyć strzałek.

W **Prompty** zmienisz instrukcje i częstotliwość podczas rozmowy. Automatyczna analiza czeka na nowe wypowiedzi. Podpowiedzi domyślnie pojawiają się co 15 sekund. Pierwsza notatka powstaje po 3 minutach nagrania, a kolejne najwcześniej co 3 minuty. Pauza zatrzymuje licznik notatki. **Odśwież** aktualizuje ją od razu i rozpoczyna nowy interwał.

Panel **Prompty** zawiera cztery rozwijane sekcje. Podpowiedzi, pytania, notatka na żywo i pełna notatka mają osobne instrukcje. Przy każdej widać bieżący model. Zmiany zapisują się automatycznie, a **Przywróć domyślną instrukcję** przywraca tylko wybrany tekst. Edytor pytań i przycisk **Prompt** w pytajce zmieniają tę samą instrukcję.

Aby otrzymać tylko pełną notatkę, ustaw **Notatka na żywo → Na żądanie** i włącz **Pełna notatka → Podsumuj przy zakończeniu spotkania**. Po nagraniu nowych wypowiedzi jest to osobne płatne wywołanie, również jeśli używasz tego samego modelu do obu notatek. Wyłączenie tej opcji pozostawia ostatnią notatkę na żywo.

Minuta najpierw wysyła modelowi całość materiałów. Jeśli dostawca zgłosi przekroczenie rozmiaru wejścia, Minuta opracuje materiał po kolei, przekazując skrót poprzednich części do następnej. Może to zwiększyć koszt i wpłynąć na szczegółowość notatki. Koszty tych wywołań sumują się w pozycji **Podsumowanie końcowe**. Dopiero gotowy wynik zastępuje notatkę roboczą.

Możesz skrócić interwał podpowiedzi do 5 lub 3 sekund, co przy częstych wypowiedziach zwiększa liczbę wywołań. Przycisk **Podpowiedz** omija odliczanie. Dla OpenAI Minuta pokazuje [kolejne fragmenty odpowiedzi](https://developers.openai.com/api/docs/guides/streaming-responses) na pytania i podpowiedzi. Przy podpowiedziach [GPT-6.1 Terra](https://developers.openai.com/api/docs/models/gpt-6.1-terra) korzysta z ustawienia `reasoning.effort=none`.

W **Ustawienia → Klucze API** wpisz klucz dostawcy do profilu prywatnego lub służbowego. Zapisany klucz znajduje się w Menedżerze poświadczeń Windows pod nazwą `Minuta/<dostawca>/<profil>`. Ma pierwszeństwo przed zmiennymi środowiskowymi `OPENAI_API_KEY`, `GEMINI_API_KEY`, `ANTHROPIC_API_KEY` z końcówką `_PERSONAL` lub `_WORK`. Dla prywatnych Gemini i Claude działają również zmienne bez końcówki. Usunięcie klucza z ustawień pozostawia zmienne środowiskowe bez zmian.

Domyślna podpowiedź proponuje gotową wypowiedź. Minuta przekazuje modelowi do 480 znaków poprzedniej podpowiedzi i lokalnie sprawdza, czy nowa propozycja powtarza pytanie lub poprzednią podpowiedź. W takim przypadku wyświetla „Brak nowej podpowiedzi”.

## Tematy i wymagania

Przed nagraniem kliknij **Tematy i wymagania ścieżki kariery** lub otwórz panel ikoną podkładki na prawym pasku. Wpisz osobno kwestie, które chcesz poruszyć. Podpowiedzi przekazują modelowi także listę tematów i w tym samym wywołaniu proszą o jej aktualizację. Częściowa odpowiedź powinna zostawić temat **Do dopytania**. Na przykład podanie nazw baz danych pozostawia otwarte pytanie o samodzielne tworzenie indeksów.

Zmiana przez model na **Omówione** lub **Odłożone** wymaga cytatu obecnego w ostatnim fragmencie transkrypcji. Ocenę modelu możesz poprawić ręcznie. Przywróć **Do dopytania**, aby wrócić do tematu. Minuta zapisuje listę od rozpoczęcia nagrania w pliku `topics.json` danego spotkania i wczytuje ją po otwarciu historii oraz wznowieniu.

**Dodaj pliki** otwiera okno wyboru plików TXT, MD i CSV w UTF-8. Minuta lokalnie porównuje słowa z pytania lub otwartych tematów i ostatnich wypowiedzi z wierszami tych plików. Model podpowiedzi lub pytań dostaje do czterech fragmentów po 600 znaków z nazwą pliku i numerem wiersza. Przy braku dopasowań dostaje początki plików. Dodatkowy kontekst zwiększa liczbę tokenów. Użyj **Odłącz**, aby usunąć plik z kolejnych wywołań.

Przed nagraniem możesz zajrzeć do historii. **Nowe spotkanie** przywróci przygotowane tematy i pliki z pamięci aplikacji. Zakończenie nagrania lub zamknięcie aplikacji odłącza pliki. Do pytań w historii możesz wybrać je ponownie dla bieżącego widoku. Treści wykorzystane w odpowiedziach i tematach mogą trafić do zapisu spotkania.

## Pytania i powrót do spotkania

Jeśli model nie odpowie, kliknij **Ponów** przy pytaniu. Minuta ponownie użyje jego treści i aktualnych ustawień modelu. Po błędzie zdjęcie pozostaje w pamięci w bieżącym widoku. Po ponownym otwarciu historii dołącz je jeszcze raz i wybierz **Ponów ze zdjęciem**.

Pod gotową odpowiedzią kliknij **Dodaj do notatki**. Treść odpowiedzi trafi do sekcji **Wybrane odpowiedzi** w aplikacji i w `Minuta.md`. Osobny przycisk **Dodaj pytanie do notatki** zapisuje samo pytanie w sekcji **Wybrane pytania**. Możesz wybrać obie opcje. Zdjęcie pozostaje poza notatką. Podczas rozmowy wybór zobaczysz w **Moich notatkach**. Później możesz go zmienić w zakładce **Pytania**. Usunięcie pytania lub odpowiedzi z notatki zachowuje je w historii. Te czynności działają lokalnie.

Kliknij **Napisz pytanie** obok **Metryk**. W prawym panelu wpisz pytanie pod historią odpowiedzi. Enter wysyła pytanie, a Shift+Enter dodaje wiersz. **Prompt** otwiera instrukcję odpowiedzi zapamiętaną również do kolejnych spotkań. Schowanie panelu zachowuje szkic w bieżącym spotkaniu. Możesz dodać jeden obraz JPEG, PNG lub WebP przyciskiem, przeciągnąć plik na formularz albo wkleić obraz do pola pytania. Kliknij miniaturę, aby usunąć załącznik. Odpowiedzi pojawiają się w kolejności rozmowy, najnowsza na dole. Przy dwóch otwartych panelach **Tylko pytania** daje im całą wysokość kolumny, a **Oba panele** przywraca drugi panel.

Po kliknięciu **Zakończ** Minuta zapisuje spotkanie i pokazuje edytowalny tytuł. Jeśli przed nagraniem pole pozostało puste, aplikacja wykorzystuje tytuł z podsumowania. Tytuł powstaje razem z podsumowaniem, bez osobnego wywołania API. Gdy model nie poda tytułu, zostaje data i godzina. Własny tytuł oraz nazwa wznowionego spotkania mają pierwszeństwo. **Zapisz** aktualizuje listę spotkań i nagłówek `Minuta.md`. Później możesz kliknąć ołówek przy tytule w historii.

Wybierz zapisane spotkanie i zakładkę **Pytania**. Otwarcie historii odczytuje lokalny plik `questions.json`. Od wersji 0.4.4 zawiera tekst pytań i odpowiedzi, czas, model, odniesienie do wcześniejszego pytania i oznaczenie zdjęcia. Wcześniejsze wersje nie zapisywały pytań. Możesz zadać nowe pytanie o wcześniejsze spotkanie bez wznawiania nagrywania. **Dopytaj** wybiera konkretną odpowiedź. Model dostaje końcowy fragment transkrypcji do 48 000 bajtów, aktualne ustalenia i kontekst do sześciu par pytań i odpowiedzi z tego spotkania, łącznie do 12 000 znaków. Ręczne notatki i odpowiedzi asystenta są oddzielone od podsumowania.

**Wznów** na ekranie zapisanego spotkania uruchamia kolejną część nagrania z aktualnie wybranymi urządzeniami i modelami. Oś czasu, notatki, pytania i koszty pozostają wspólne. Minuta zapisuje kolejne pliki `audio-0002.wav`, `audio-0003.wav` itd. Przed aktualizacją eksportu zachowuje jego kopię, np. `Minuta-przed-0002.md`.

Minuta przekształca obraz lokalnie do JPEG o dłuższej krawędzi do 2048 pikseli i wysyła go tylko z tym pytaniem do wybranego modelu. Model musi obsługiwać obrazy. Minuta nie zapisuje zdjęcia w plikach spotkania. Domyślnie do podpowiedzi dodaje krótki fragment tekstu ostatniego pytania i odpowiedzi. Możesz wyłączyć tę funkcję w **Promptach**. W przypadku [Gemini 4 Neon](https://aistudio.google.com/docs/thinking) Minuta stosuje niski poziom rozumowania tylko dla podpowiedzi.

## Koszty API

Przycisk **Metryki** włącza lub ukrywa bieżące koszty, czasy i poziomy sygnału. Domyślnie są schowane. Minuta pamięta wybór. Czas ostatniej pełnej odpowiedzi i odliczanie do następnego wywołania widać osobno. Koszt dopytywania po spotkaniu zwiększa sumę w aplikacji i w `costs.json`. Średnia USD/h obejmuje tylko czas i koszty nagrywania z analizą. Dopytanie po zakończeniu spotkania pozostawia eksport `Minuta.md` bez zmian.

Pasek podczas rozmowy i w historii pokazuje szacunek w USD oraz średnią w USD/h. Minuta dzieli koszt przez czas nagrania z pominięciem pauz. Szczegóły pokazują osobno koszt godzinowy transkrypcji i analizy oraz tokeny rozumowania, gdy dostawca je raportuje. Panel **Koszty API** sumuje koszty i czas spotkań z wyceną z danego miesiąca lub całej historii. Zestawienie każdego nowego spotkania trafia do `costs.json` i `Minuta.md`.

Kliknij pasek lub czas obok podpowiedzi, aby zobaczyć liczbę wywołań, modele, tokeny i czasy udanych odpowiedzi. **Czekanie** mierzy czas od pierwszej nowej, zatwierdzonej wypowiedzi do automatycznego wywołania, bez pauz. **Pierwszy tekst** i **Całość** mierzą czas od rozpoczęcia żądania w interfejsie do otrzymania pierwszego fragmentu i pełnej odpowiedzi. Przy odpowiedzi dostarczonej w całości te dwa czasy są równe. Pomiary są przechowywane w `costs.json` od wersji 0.4.1.

Paski mikrofonu i komputera pokazują chwilowy poziom sygnału. Czas w szczegółach dotyczy wysłanego audio. Minuta pomija dłuższą ciszę w transkrypcji OpenAI i zostawia krótki zapas dźwięku wokół wypowiedzi. Do Gemini przesyła również ciszę.

Koszt transkrypcji opiera się na czasie próbek wysłanych do API. Strumienie mikrofonów i dźwięku komputera są liczone osobno. Stawki za minutę to 0,017 USD dla [GPT Live Transcribe](https://developers.openai.com/api/docs/models/gpt-live-transcribe), 0,0045 USD dla [GPT Transcribe](https://developers.openai.com/api/docs/models/gpt-transcribe) oraz średnio 0,0064 USD dla [Gemini Transcribe Live](https://aistudio.google.com/docs/pricing#gemini-transcribe-live-1). Lokalny Whisper kosztuje 0 USD w API.

Analiza korzysta z raportów zużycia z odpowiedzi i standardowych cenników [OpenAI](https://developers.openai.com/api/docs/pricing), [Google](https://aistudio.google.com/docs/pricing) i [Anthropic](https://platform.claude.com/docs/en/about-claude/pricing) z 14.12.2026. Przy nieznanej stawce lub braku tokenów widoczna jest suma częściowa. Szacunki nie uwzględniają podatków, rabatów, darmowych limitów i żądań bez odpowiedzi serwera.

## Dane

Dostawca transkrypcji w chmurze otrzymuje dźwięk w dwóch grupach, języki i słownik. Do podpowiedzi, pytań i notatki na żywo Minuta przekazuje fragment transkrypcji, bieżącą notatkę i odpowiednią instrukcję. Model pełnej notatki otrzymuje cały transkrypt z mówcami i czasem, tytuł, języki, kontekst spotkania, słownik pojęć, notatkę roboczą, ręczne notatki oraz zaznaczone pytania i odpowiedzi. Każde zaznaczenie działa niezależnie. Zdjęcia nie wchodzą do pełnej notatki. Wywołania obciążają wybrane konto API. Do pracy lokalnej wybierz **Whisper** i wyłącz analizę. Whisper może mieć większe opóźnienie i trudniej radzić sobie z mieszaniem języków.

**Folder spotkań** otwiera `%LOCALAPPDATA%/io.github.kamkie.minuta/Spotkania`. Każde spotkanie ma nagranie WAV, metadane, transkrypcję i dokument `Minuta.md`. Po wygenerowaniu skrótu powstaje również `summary.md`. Przy utracie połączenia zapis WAV trwa, a transkrypcja może zawierać przerwę.

## Budowanie i testy

Windows x64, Rust stable MSVC, Visual Studio Build Tools z C++ i Windows SDK, WebView2 oraz PowerShell 7. Node i Playwright służą do testowania interfejsu.

```powershell
./prepare.ps1 -WithWhisper
cargo fmt --all --check
cargo test --locked --release
cargo clippy --locked --release --all-targets -- -D warnings
./tests/speech.ps1
npm ci
npx playwright install chromium
npm test
```

Flaga `-WithWhisper` pobiera binaria whisper.cpp i model small q5_1 z weryfikacją SHA-256. Można je dodać później przez `./whisper.ps1`. Przy przenoszeniu programu zachowaj katalog `whisper` obok EXE. Test polskiej mowy wymaga głosu SAPI w Windows. Test UI Automation otwiera syntetyczny panel Win32. Testy korzystają z lokalnych serwerów i symulacji komunikacji z dostawcami.

## Kontrole na GitHubie

Dependabot co tydzień sprawdza zależności Cargo, npm i GitHub Actions. [CI](https://github.com/kamkie/minuta/actions/workflows/ci.yml) uruchamia się dla pull requestów, zmian na `main` i tagów wydań. Sprawdza formatowanie i ostrzeżenia Clippy, uruchamia testy Rust na Windows oraz Playwright w Chromium i buduje EXE. CodeQL analizuje Rust, JavaScript i workflow GitHub Actions. Testy oznaczone `#[ignore]`, w tym test polskiej mowy, uruchamia się osobno.

## Wydanie na GitHubie

1. Ustaw tę samą wersję w `Cargo.toml` i `tauri.conf.json`. Uruchom `cargo check`, aby odświeżyć `Cargo.lock`. Uwzględnij te zmiany w pull requeście.
2. Po scaleniu oznacz wybrany commit z `main` tagiem `vMAJOR.MINOR.PATCH`. Poniższe polecenia pobierają numer wersji z wybranego commita.

   ```powershell
   git fetch origin
   $commit = git rev-parse origin/main
   $version = (git show "${commit}:tauri.conf.json" | ConvertFrom-Json).version
   git tag -a "v$version" $commit -m "Minuta $version" && git push origin "refs/tags/v$version"
   ```

3. CI porówna tag z wersją aplikacji i ponownie wykona kontrole. Po ich pomyślnym zakończeniu opublikuje [wydanie](https://github.com/kamkie/minuta/releases) z automatycznym opisem zmian, plikiem `Minuta-<wersja>.exe` dla Windows x64 i sumą `.sha256`. Opcjonalny Whisper można doinstalować skryptem `./whisper.ps1` po umieszczeniu EXE w `dist`.

Po pobraniu obu plików do jednego katalogu sprawdź sumę w PowerShell. Wynik `True` oznacza zgodność.

```powershell
$exe = 'Minuta-0.5.1.exe'
(Get-FileHash $exe -Algorithm SHA256).Hash -eq ((Get-Content "$exe.sha256") -split ' ')[0]
```
