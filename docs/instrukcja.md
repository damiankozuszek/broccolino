# Instrukcja Broccolino

[← README](../README.md)

## Instalacja serwera

Potrzebny jest Docker z Compose. Skopiuj [`compose.yaml`](../compose.yaml) do pustego katalogu na serwerze i w nim uruchom:

```bash
docker compose up -d
docker compose exec broccolino cat /data/key.txt
```

Ostatnie polecenie pokazuje klucz serwera. Podaj go w panelu `http://ADRES_SERWERA:7421`, zakładając pierwsze konto
administratora. Zrób jego kopię w bezpiecznym miejscu: pozwala odzyskać to konto i daje dostęp do jego plików.

- **Aktualizacja:** `docker compose pull && docker compose up -d`. Z `:latest` w `image` nie trzeba przy tym nigdy zmieniać pliku.
- **Konkretna wersja:** wpisz jej numer w `image`, np. `:0.4.1`, i ponownie `docker compose up -d`.
- **Dane** leżą w `./data`. Inne miejsce ustawia się w `volumes`.
- **Zapora:** porty otwarte przez Dockera omijają `ufw`. Żeby słuchać tylko w jednej sieci, wpisz w `ports`
  np. `"192.168.1.10:7420:7420"`.

### Panel WWW

Panel działa pod adresem `http://ADRES_SERWERA:7421`. Loguje się do niego e-mailem i hasłem. Po zalogowaniu widać jedno drzewo folderów i plików: strzałka rozwija folder na miejscu, a nazwa go otwiera.

- **Zaznaczanie** działa jak w Windows: kliknięcie zaznacza, Ctrl i Shift zaznaczają więcej, a podwójne kliknięcie otwiera.
  Na telefonie stuknięcie otwiera, przytrzymanie zaznacza, a przeciągnięcie bez odrywania palca obejmuje kolejne pozycje.
  Zaznaczone można razem udostępnić, pobrać (jako ZIP), wyciąć, skopiować albo przenieść do kosza.
- **Przenoszenie:** Ctrl+X, Ctrl+C i Ctrl+V albo przeciąganie myszą na folder lub element ścieżki, także kilku pozycji naraz.
  Ctrl podczas przeciągania kopiuje, a zatrzymanie się nad zwiniętym folderem rozwija go. Wklejać można też prawym przyciskiem
  w pustym miejscu listy, a na telefonie z menu „+”. F2 zmienia nazwę. Nic nie jest przy tym zastępowane: zajęta nazwa
  dostaje dopisek `(2)`. Kopia nie zajmuje dodatkowego dysku na serwerze, ale liczy się do limitu konta.
- **Trzy kropki** albo prawy przycisk myszy: wszystkie czynności na pliku lub folderze, także poprzednie wersje.
- **Plus**: nowy plik Markdown lub tekstowy, nowy folder i wysyłanie plików. Pliki można też przeciągnąć na stronę, od razu na wybrany folder.
- **Edytor:** otwiera każdy plik tekstowy, także bez rozszerzenia. Rozpoznaje ponad sto rodzajów po nazwie albo treści i koloruje
  składnię, m.in. PowerShell, bash, Python, Rust, Lisp i AutoLISP. Na pasku pod tekstem można zmienić rodzaj pliku, kodowanie i końce
  wierszy. Pliki w starszych polskich kodowaniach (Windows-1250, ISO-8859-2, CP852) i w UTF-16 zapisują się w tym samym kodowaniu.
- **PDF, Word, Excel i PowerPoint** otwierają się na stronie, tylko do odczytu, i nie są wysyłane do żadnej zewnętrznej usługi.
  PDF ma wyszukiwanie, odnośniki i skok do strony, a duży plik pobiera się tylko w tych częściach, które oglądasz. Arkusze pokazują
  zapisane wyniki, także z plików `.ods`. Wykresów w arkuszach i prezentacjach nie widać, a układ może się nieco różnić od programu
  Office. Pliki sprzed 2007 roku (`.doc`, `.xls`, `.ppt`) oraz dokumenty Office z hasłem trzeba pobrać.
- **Nietypowe pliki:** z dokumentów `.odt` widać sam tekst, z archiwów ZIP spis zawartości, a `.gz` rozpakowuje się do podglądu.
  Teksty większe niż 16 MB otwierają się we fragmentach, a pozostałe pliki jako bajty.
- **Wysyłanie i pobieranie:** panel w rogu pokazuje postęp każdego pliku i całości. Anulować można jeden plik albo wszystkie.
  Duże pliki idą w częściach, więc zerwane połączenie nie cofa ich do zera, dopóki karta przeglądarki jest otwarta.
- **Obrazy** otwierają się na stronie. Kółko myszy, podwójne kliknięcie albo uszczypnięcie przybliża, a przesunięcie w bok
  pokazuje następne zdjęcie.
- **Pliki tekstowe** otwierają się w edytorze z kolorowaniem składni, wyszukiwaniem i zamianą.
  Markdown ma też podgląd, także obok tekstu. Ctrl+S zapisuje. Jeśli ktoś w tym czasie zmienił ten sam plik, panel o tym
  uprzedza i niczego nie nadpisuje.
- **Lupa** szuka w nazwach plików i folderów oraz w treści plików tekstowych do 8 MB (Markdown, TXT, CSV, kod i podobne).
  Wielkość liter i polskie znaki nie mają znaczenia. Dokumentów Word i PDF w środku nie przeszukuje. Bardzo duże zbiory
  sprawdza przez 10 sekund, od najnowszych plików, i mówi, jeśli nie zdążył przejrzeć wszystkich.
- **Awatar** w prawym górnym rogu: ostatnie zmiany, udostępnienia, kosz, urządzenia, hasło, motyw (jasny, ciemny albo taki jak w systemie), a dla administratorów także
  zarządzanie kontami.
- Po restarcie serwera trzeba zalogować się ponownie. Panel wyłącza usunięcie portu 7421 z `ports`.

### Dostęp z internetu

Port 7421 sam nie szyfruje ruchu, więc do internetu wystawiaj go tylko przez proxy z HTTPS, np. Nginx Proxy Manager:

- Przekazuj domenę na `http://ADRES_SERWERA:7421`.
- Włącz „Websockets Support”. Tą samą drogą łączy się wtedy także program na komputerze i nie trzeba otwierać portu 7420.
- Własna konfiguracja nginx potrzebuje `proxy_http_version 1.1`, nagłówków `Upgrade` i `Connection` oraz
  `X-Forwarded-Proto`. Przeglądarka wysyła pliki w częściach po 4 MB, więc
  `client_max_body_size` musi wynosić co najmniej `5m`. Dla WebDAV musi być większe niż największy plik.

W programie podaj wtedy adres domeny, np. `https://pliki.example.com`. Własny urząd certyfikacji wskazuje zmienna `SSL_CERT_FILE`.
W domu szybszy jest adres lokalny `192.168.1.10`, bo omija proxy.

### Konta

Każde konto ma własne pliki, historię i kosz. Nikt, także administrator, nie widzi w panelu cudzych plików.

- **Zakładanie:** administrator dodaje konto w „Administracja”. Hasło ustawia właściciel konta przez jednorazowy link, który
  działa 7 dni. Link przychodzi e-mailem, jeśli serwer umie je wysyłać, a administrator i tak może go skopiować.
- **Miejsce:** limit obejmuje obecne pliki i kosz, bez poprzednich wersji. Gdy się skończy, nowe pliki czekają na komputerze,
  a reszta zmian synchronizuje się dalej. Administratorów limit nie dotyczy.
- **Ranga:** administrator może nadać i odebrać uprawnienia administratora. Konta założonego jako pierwsze (właściciela
  serwera) nikt inny nie może zmienić ani usunąć.
- **Blokada i usunięcie:** blokada od razu odcina panel i urządzenia, a pliki zostają na serwerze. Usunięcie kasuje je na stałe.
- **Zapomniane hasło:** „Nie pamiętam hasła” wysyła link działający godzinę. Wymaga to skonfigurowania poczty (SMTP)
  w „Administracja”. Bez poczty link daje administrator, a właściciel serwera używa klucza z `key.txt`.
- **Urządzenia:** komputer po zalogowaniu dostaje własny klucz, a hasła nie zapamiętuje. Pojedyncze urządzenie odłącza się
  w panelu na stronie „Konto”. Zmiana hasła nie rozłącza urządzeń.
- Po 10 nieudanych próbach logowanie na dany adres jest wstrzymane na kwadrans.

### Udostępnianie

Zaznacz pliki lub foldery i wybierz „Udostępnij”. Najpierw decydujesz komu, a potem na co pozwalasz: wyświetlać, pobierać,
edytować (razem z usuwaniem), udostępniać dalej, a w folderach także wysyłać nowe pliki.

**Innej osobie z tego serwera** – wpisz kilka liter jej imienia albo cały e-mail.

- Folder, który wolno wyświetlać i pobierać, pojawia się od razu wśród plików tej osoby, w panelu i na jej komputerach. Może go
  u siebie przenieść albo zmienić mu nazwę; u innych nic się wtedy nie zmienia.
- Pojedyncze pliki i foldery bez zgody na pobieranie są tylko w panelu, pod listą plików.
- Miejsce zajmuje tylko u właściciela, także to, co dodadzą inni.
- Usunięcie pliku w folderze usuwa go u wszystkich. Wraca z kosza, także z kosza właściciela.
- Usunięcie całego folderu przez odbiorcę oznacza rezygnację i nie rusza plików pozostałych. Bezpieczniej zrobić to
  przyciskiem „Zrezygnuj z folderu…” w panelu.
- Usunięcie folderu przez właściciela albo odebranie dostępu usuwa go u odbiorców.
- Zmiany, na które brakuje uprawnień, nie są wysyłane: zmienione pliki zostają na komputerze, a usunięte wracają.
- Udostępniając dalej, można dać najwyżej tyle praw, ile się ma. Odebranie ich tej osobie odbiera je też wszystkim po niej.

**Linkiem publicznym** – dla każdego, kto dostanie adres. Działa 90 dni, chyba że wpiszesz inną liczbę albo zostawisz
pole puste (bez terminu). Przy zmianie linku widać, ile dni zostało; wygasły odnowisz, wpisując zamiast 0 inną liczbę. Można dodać hasło. Strzałka przy „Kopiuj link” daje osobne adresy, które otwierają sam obraz
w przeglądarce albo od razu pobierają plik. Link działa też po zmianie nazwy lub przeniesieniu pliku na komputerze. Z samym prawem do wysyłania
folder staje się skrzynką, do której można wrzucać pliki, nie widząc jej zawartości.

Bez prawa do pobierania panel nie daje przycisku ani oryginałów w ZIP, ale tego, co widać na ekranie, nie da się ochronić przed
skopiowaniem. Wszystko, co udostępniasz osobom i linkami, oraz to, co udostępniono Tobie, pokazują „Udostępnienia” w menu awatara.

### Dysk sieciowy (WebDAV)

Własne pliki można podłączyć jako dysk bez instalowania programu: w Eksploratorze, Finderze, menedżerze plików w Linuksie albo
aplikacji w telefonie. W panelu, na stronie „Konto”, wybierz „Dodaj dostęp”. Panel poda adres `https://pliki.example.com/dav/`,
nazwę użytkownika i osobne hasło. Hasło do panelu tu nie działa.

- **Tylko odczyt:** takim hasłem nie da się niczego zmienić ani usunąć.
- Hasła z zapisem też są bezpieczne dla plików: usunięte trafiają do kosza, a zastąpione zostają w historii wersji.
- Każdy dostęp można usunąć osobno. Zmiana hasła do panelu ich nie wyłącza, a zablokowanie konta tak.
- **Windows** łączy się tylko z adresem `https://`. Nie pobiera też plików większych niż 50 MB, dopóki nie zwiększy się
  `FileSizeLimitInBytes` w rejestrze (`HKLM\SYSTEM\CurrentControlSet\Services\WebClient\Parameters`). Do codziennej pracy
  szybszy i wygodniejszy jest program dla Windows.
- Pliki udostępnione tylko do oglądania w panelu nie pojawiają się na tym dysku.

SMB serwer nie obsługuje. Pliki leżą na nim pocięte na bloki, więc wymagałoby to drugiego serwera z szerokimi uprawnieniami,
a SMB i tak nie powinno się wystawiać do internetu.

### Kolejność aktualizacji

Najpierw serwer, potem urządzenia. Nowszy serwer obsługuje klientów od wersji protokołu `MIN_PROTO`; zbyt stary klient
dostaje czytelny komunikat. Przed zmianą układu bazy serwer zapisuje jej kopię `meta.db.ukladN`. Starsza wersja programu
nie uruchomi się na nowszej bazie, więc po takiej aktualizacji nie wystarczy wrócić do poprzedniego obrazu. Przywrócenie
kopii bazy cofa też wszystkie późniejsze zmiany plików, więc to ostateczność.

**Z wersji 0.4.3 na 0.5.0:** jeśli w `compose.yaml` obraz kończy się na `:0.4`, zmień go na `:latest` albo `:0.5`. Poza tym nic się nie zmienia.

**Z wersji 0.4.2 na 0.4.3:** nic nie trzeba zmieniać. Synchronizacja działa z każdym serwerem 0.4, ale okna programu dla Windows
(udostępnianie, wersje, kosz) i dane konta w menu ikony wymagają serwera 0.4.3.

**Z wersji 0.4.0 na 0.4.1:** konta i udostępnienia przechodzą same, a serwer zapisuje obok kopię `accounts.db.uklad1`. Dotychczasowe
programy działają dalej; do łączenia się adresem `https://` potrzebny jest program 0.4.1.

**Z wersji 0.3 na 0.4:** po aktualizacji serwera otwórz panel i załóż konto administratora, podając dotychczasowe hasło panelu
albo klucz. Wszystkie obecne pliki należą do tego konta. Połączone urządzenia działają dalej bez zmian, także ze starszym
programem. Program 0.4 nie połączy się ze starszym serwerem.

**Z wersji 0.2 na 0.3:** biblioteki stają się folderami głównymi jednego drzewa, razem z historią i koszem. Połączone
urządzenia działają dalej bez zmian, także ze starszym programem. Nazwy bibliotek różniące się tylko wielkością liter dostają
dopisek `(2)`, a znaki niedozwolone w Windows zmieniają się w `_`.

## Program dla Windows

Pobierz `Broccolino-client-….exe` z [wydań](https://github.com/damiankozuszek/broccolino/releases) i uruchom. Nie wymaga
uprawnień administratora; potrzebny jest Windows 10 1809 lub nowszy. Program nie ma podpisu cyfrowego, więc Windows może ostrzec
przed nieznanym wydawcą („Więcej informacji” → „Uruchom mimo to”).

W oknie konfiguracji podaj adres serwera (np. `192.168.1.10` albo `https://pliki.example.com`), e-mail i hasło. W Eksploratorze pojawi się Broccolino ze wszystkimi plikami z serwera:

- **Chmurka:** plik jest tylko na serwerze i nie zajmuje miejsca. Pobiera się przy otwarciu, więc wymaga wtedy połączenia.
- **Ptaszek:** plik jest też na dysku i otwiera się bez sieci. Zmiany wysyłają się same.
- **„Zawsze zachowuj na tym urządzeniu”** w menu pliku lub folderu pobiera go na stałe, razem z tym, co dojdzie do folderu później.
- **„Zwolnij miejsce”** usuwa treść z dysku, a plik zostaje na serwerze.

**„Trzymaj wszystko na tym komputerze”** (w oknie konfiguracji) pobiera wszystko, także to, co pojawi
się później. „Zwolnij miejsce” działa wtedy jako wyjątek. Wyłączenie opcji niczego nie usuwa z dysku.

**Ikona przy zegarze** pokazuje konto, zajęte miejsce i stan synchronizacji, a w menu ma ostatnie zmiany, udostępnienia, kosz,
panel w przeglądarce, folder lokalny i konfigurację.

**Prawy przycisk w Eksploratorze:** pozycja „Broccolino” na plikach i folderach z serwera pozwala je udostępnić albo przywrócić
poprzednią wersję pliku. W Windows 11 jest pod „Pokaż więcej opcji” (albo Shift i prawy przycisk).

Oba polecenia otwierają zwykłe okna Windows. W oknie wersji można też zapisać starszą wersję obok, bez przywracania.

Ostatnie zmiany, udostępnienia i kosz z menu ikony też są zwykłymi oknami Windows, z wyszukiwaniem po nazwie.

**Konfiguracja** pokazuje połączenie. Program nie przechowuje hasła, tylko klucz tego komputera, więc kropki w polu hasła są
symboliczne. „Odłącz” i odinstalowanie zostawiają pliki pobrane na dysk i nie zmieniają niczego na serwerze.

Aktualizacja to uruchomienie nowszego instalatora.

Usunięcie pliku z chmurką usuwa go także z serwera (trafia tam do kosza), tak samo jak każdego innego.

## Klient w wierszu poleceń

Program `broc` dla Windows i Linuksa jest w [wydaniach](https://github.com/damiankozuszek/broccolino/releases). Domyślnie trzyma
wszystkie pliki na dysku; dysk wirtualny w Windows włącza opcja `--virtual` przy `broc init`.

Znane ograniczenie Windows: jeśli program od razu dopisuje na koniec pliku, którego treści nie ma jeszcze na dysku
(np. dziennika), pierwsza próba kończy się błędem 1450. Plik się wtedy pobiera, a następna próba już się udaje.

```powershell
broc init C:\Pliki --server 192.168.1.10:7420 --email ja@example.com
broc watch C:\Pliki
```

Na serwerze jest jedno drzewo folderów. `broc init` łączy folder z całym drzewem albo, z opcją `--path`, tylko z jego częścią:

```powershell
broc init C:\Faktury --server 192.168.1.10:7420 --path Dom/Faktury --email ja@example.com
```

- Program zapyta o hasło. W skryptach zastępuje to `--password-file`, a `--key-file key.txt` łączy kluczem serwera
  z plikami jego właściciela.

- Brakujący folder na serwerze powstaje przy `init`. Jeden komputer może mieć kilka takich folderów.
- Gdy ktoś usunie, przeniesie albo przemianuje na serwerze folder podany w `--path`, urządzenie zgłasza błąd i zostawia swoje
  pliki w spokoju. Aby je połączyć ponownie, usuń z ich folderu katalog `.broccolino` i użyj `broc init`; pliki, które
  serwer już ma, nie są przesyłane drugi raz.

### Synchronizacja w tle

Windows, polecenie z folderu, w którym programy mają zostać na stałe:

```powershell
broc autostart C:\Pliki
```

Folder synchronizuje się odtąd bez otwartego okna, także po ponownym zalogowaniu. Ikona przy zegarze pokazuje stan: żółta kropka
to sprawdzanie zmian, czerwona to problem. Kliknięcie otwiera listę folderów i dzienniki. Można dodać kilka folderów.
`broc autostart` pokazuje listę, a `broc autostart C:\Pliki --off` wyłącza folder.

Przed podmianą programów na nowsze wybierz z ikony „Zakończ”, a potem uruchom `broc-tray.exe`.

Linux: usługa użytkownika w `~/.config/systemd/user/broccolino.service`, włączana przez
`systemctl --user enable --now broccolino` (bez zalogowania działa po `loginctl enable-linger`):

```ini
[Service]
ExecStart=/usr/local/bin/broc watch %h/Pliki
Restart=always
RestartSec=30

[Install]
WantedBy=default.target
```

`broc sync FOLDER` synchronizuje raz. Bez Dockera serwer uruchamia `broc-server --data D:\broccolino`.

## Wersje i kosz

```powershell
broc versions C:\Pliki\raport.docx
broc restore C:\Pliki\raport.docx --version 123
broc trash C:\Pliki
broc restore C:\Pliki\Umowy
broc empty-trash C:\Pliki
```

- Usunięte pliki i zastąpione wersje są trzymane po 30 dni. Czas zmienia się w `command` w `compose.yaml`.
- Polecenia działają obok trwającego `broc watch`. Przywrócone pliki trafiają na wszystkie urządzenia.
- Przywrócenie starszej wersji nie kasuje obecnej: ona też zostaje w historii.
- Zmiana nazwy lub przeniesienie nie trafia do kosza, a historia idzie za plikiem.
- `broc restore FOLDER` przywraca wszystko, co jest w koszu pod tą ścieżką. Pustych folderów kosz nie pamięta.
- Kosz jest wspólny dla wszystkich urządzeń; `broc` pokazuje i opróżnia część z połączonego folderu, a panel z oglądanego.
  Opróżnienie kasuje też wersje tych plików sprzed zmian nazwy.

Serwer zwalnia miejsce godzinę po starcie i potem raz na dobę (`--clean-now`: od razu). Paczka jest przepisywana,
gdy co najmniej 1/4 jej zawartości to śmieci. Bloki wysłane w ciągu ostatnich 48 godzin są chronione do restartu serwera.
Po skoku zegara o ponad tydzień jedno czyszczenie historii jest pomijane.

## Jak to działa

| Element | Rozwiązanie | Po co |
|---|---|---|
| Podział plików | FastCDC, bloki 256 KB – 4 MB (śr. 1 MB), BLAKE3 | zmiana w dużym pliku przesyła tylko okolicę zmiany |
| Sieć | jedno pytanie „czego nie masz?", potem strumień bloków na maks. 4 połączeniach | liczba plików nie mnoży opóźnień sieci |
| Wysyłanie | plik czytany raz; hashe i transfer idą jednocześnie przez kolejkę 32 MB | sieć nie czeka na policzenie całego pliku |
| Przenosiny | rozpoznawane po identyfikatorze pliku, rozmiarze i czasie | folder 50 GB zmienia nazwę bez czytania treści |
| Odbiór | nowe i przeniesione foldery wstawiane jedną operacją | przenoszenie plików pojedynczo było najwolniejszym etapem |
| Szyfrowanie | Noise `NNpsk0`, osobny klucz 256 bitów dla urządzenia; AES-GCM, a bez sprzętowego AES ChaCha20 | poufność i uwierzytelnienie bez certyfikatów |
| Kompresja | zstd, tylko gdy próbka bloku się kompresuje | zdjęcia i wideo nie tracą czasu |
| Dane na serwerze | paczki do 1 GB, tylko dopisywanie | brak milionów małych plików i osobnych fsync |
| Metadane | SQLite, jedno drzewo, każda zmiana dostaje kolejny numer rewizji | klient pyta „co nowego od N?" |
| Powiadomienia | otwarte połączenie, serwer sam wysyła małe zmiany z treścią | brak odpytywania |
| Mało rund | pytanie o zmiany idzie w powitaniu; pliki do 64 KB jadą z listą zmian, a do 256 KB łącznie z commitem | liczy się przy dużych opóźnieniach |

### Gwarancje

- Commit następuje po trwałym zapisaniu bloków, na które wskazuje.
- Serwer przyjmuje zmianę tylko od klienta, który znał aktualną wersję pliku. Inaczej jest konflikt.
- Przy konflikcie wersja z serwera zostaje pod swoją nazwą, a lokalna dostaje nazwę `… (konflikt URZĄDZENIE data)`.
- Plik uchodzi za niezmieniony tylko przy tym samym rozmiarze, czasie i identyfikatorze w systemie plików.
- Edycja wygrywa z usunięciem.
- Plik jest podmieniany atomowo, po sprawdzeniu hashy wszystkich bloków.
- Nieczytelny katalog lub plik nigdy nie jest traktowany jako usunięty.
- Klient odmawia pracy, gdy serwer ma starsze dane, został podmieniony albo nie ma już połączonego folderu.
- Ścieżki nie mogą różnić się samą wielkością liter (na Linuksie druga dostaje nazwę jak przy konflikcie); każdy wpis leży w istniejącym katalogu.

### Czego nie synchronizuje

`Thumbs.db`, `desktop.ini`, `.DS_Store`, blokady Office `~$*`, dowiązania, uprawnienia plików.
Zmiana samego czasu modyfikacji nie jest przesyłana.

## Kod

`chunk` bloki · `store` paczki · `meta` rewizje i reguły konfliktów · `net` szyfrowanie i ramki · `accounts` konta i poczta · `server` · `server/web` panel · `server/dav` WebDAV · `server/search` wyszukiwanie · `face` brokuł i kolory terminala ·
`client/scan` wykrywanie zmian · `client/push` · `client/pull` · `client/transfer` równoległość · `client/watch` ·
`client/setup`, `client/traymenu`, `client/explorer`, `client/browser` okna i menu w Windows · `bin/tray` ikona w Windows

```powershell
cargo test
cargo test chaos_many -- --ignored
python tools/bench.py target\release
```

`BROC_TRACE=1` przed `broc sync` wypisuje czas każdego etapu.

Uwaga na NTFS: kilka wątków przenoszących pliki do **tego samego** folderu działa ok. 36 razy wolniej niż wątki
z osobnymi folderami. Dlatego operacje na wielu plikach idą przez `util::par_by_dir`.

Pomiar przez symulowany internet (RTT 30 ms, 100 Mb/s; bez strat pakietów i rozpędzania TCP):

```powershell
cargo build --release --examples --bins
python tools/bench_wan.py target\release target\release\examples\netsim.exe 30 100
```

Testy `chaos` losowo zmieniają pliki na trzech urządzeniach i sprawdzają, że drzewa się zeszły i żadna treść nie zginęła.
Zmiana parametrów w `chunk.rs` psuje deduplikację z istniejącymi danymi.

[MIT](../LICENSE). Panel zawiera czcionkę [JetBrains Mono](https://github.com/JetBrains/JetBrainsMono) na licencji OFL 1.1 (`src/server/panel/OFL.txt`) oraz edytor z bibliotek
CodeMirror i markdown-it (`src/server/panel/LICENSES.txt`), który składa `python tools/editor/build.py`. Karty w README rysuje `python tools/readme.py`.
