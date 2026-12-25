# Broccolino

```
   .oOOOo.
 .oO0OOO0Oo.
(O0OOO0OOO0O)
 `~|     |~`
  \| ^ ^ |/
   |  u  |
   '-----'
```

Silnik synchronizacji plików: serwer (`broc-server`) i klient (`broc`). Priorytety: nie zgubić danych, a potem szybkość.

**Stan: wczesna wersja. Nie używaj jej jeszcze jako jedynej kopii ważnych plików.**

## Instalacja serwera

Potrzebny jest Docker z Compose. Repozytorium i obraz są prywatne, więc serwer musi się raz zalogować. Hasłem jest
[token GitHuba](https://github.com/settings/tokens/new?scopes=read:packages&description=broccolino-serwer) (classic)
z samym uprawnieniem `read:packages`:

```bash
docker login ghcr.io -u damiankozuszek
```

Potem skopiuj [`compose.yaml`](compose.yaml) do pustego katalogu na serwerze i w nim uruchom:

```bash
docker compose up -d
docker compose exec broccolino cat /data/key.txt
```

Ostatnie polecenie pokazuje klucz dostępu. Zapisz go na swoim urządzeniu w pliku, np. `key.txt`, i zrób jego kopię
w bezpiecznym miejscu. Kto ma klucz, ma dostęp do wszystkich plików.

- **Aktualizacja:** `docker compose pull && docker compose up -d`
- **Konkretna wersja:** wpisz jej numer w `image`, np. `:0.3.0`, i ponownie `docker compose up -d`.
- **Dane** leżą w `./data`. Inne miejsce ustawia się w `volumes`.
- **Zapora:** porty otwarte przez Dockera omijają `ufw`. Żeby słuchać tylko w jednej sieci, wpisz w `ports`
  np. `"192.168.1.10:7420:7420"`.

### Panel WWW

Panel działa pod adresem `http://ADRES_SERWERA:7421`. Przy pierwszym wejściu ustawia się hasło, potwierdzając je kluczem
dostępu. Panel pokazuje drzewo folderów, pliki, ostatnie zmiany i połączone urządzenia. Pozwala pobierać pliki, przywracać
wersje, zarządzać koszem i usuwać foldery (trafiają do kosza). Nie służy do wysyłania plików. Motyw jasny albo ciemny wybiera się w prawym górnym rogu.

- Port 7421 nie szyfruje ruchu, więc hasło jest widoczne w sieci. Nie wystawiaj go do internetu. Do dostępu spoza domu użyj
  VPN albo proxy z HTTPS, które przekazuje nagłówek `X-Forwarded-Proto`.
- Zapomniane hasło ustawia się ponownie przyciskiem „Nie pamiętam hasła” i kluczem dostępu.
- Po restarcie serwera trzeba zalogować się ponownie. Panel wyłącza usunięcie portu 7421 z `ports`.

### Kolejność aktualizacji

Najpierw serwer, potem urządzenia. Nowszy serwer obsługuje klientów od wersji protokołu `MIN_PROTO`; zbyt stary klient
dostaje czytelny komunikat. Przed zmianą układu bazy serwer zapisuje jej kopię `meta.db.ukladN`. Starsza wersja programu
nie uruchomi się na nowszej bazie, więc po takiej aktualizacji nie wystarczy wrócić do poprzedniego obrazu. Przywrócenie
kopii bazy cofa też wszystkie późniejsze zmiany plików, więc to ostateczność.

**Z wersji 0.2 na 0.3:** biblioteki stają się folderami głównymi jednego drzewa, razem z historią i koszem. Połączone
urządzenia działają dalej bez zmian, także ze starszym programem. Nazwy bibliotek różniące się tylko wielkością liter dostają
dopisek `(2)`, a znaki niedozwolone w Windows zmieniają się w `_`.

## Program dla Windows

Pobierz `Broccolino-…-instalator.exe` z [wydań](https://github.com/damiankozuszek/broccolino/releases) i uruchom. Nie wymaga
uprawnień administratora; potrzebny jest Windows 10 1809 lub nowszy. Program nie ma podpisu cyfrowego, więc Windows może ostrzec
przed nieznanym wydawcą („Więcej informacji” → „Uruchom mimo to”).

W oknie połączenia podaj adres serwera i klucz dostępu. W Eksploratorze pojawi się Broccolino ze wszystkimi plikami z serwera:

- **Chmurka:** plik jest tylko na serwerze i nie zajmuje miejsca. Pobiera się przy otwarciu, więc wymaga wtedy połączenia.
- **Ptaszek:** plik jest też na dysku i otwiera się bez sieci. Zmiany wysyłają się same.
- **„Zawsze zachowuj na tym urządzeniu”** w menu pliku lub folderu pobiera go na stałe, razem z tym, co dojdzie do folderu później.
- **„Zwolnij miejsce”** usuwa treść z dysku, a plik zostaje na serwerze.

Kliknięcie ikony przy zegarze pokazuje stan, dzienniki i odłączanie. Odłączenie i odinstalowanie zostawiają pliki pobrane na
dysk i nie zmieniają niczego na serwerze. Aktualizacja to uruchomienie nowszego instalatora.

Usunięcie pliku z chmurką usuwa go także z serwera (trafia tam do kosza), tak samo jak każdego innego.

## Klient w wierszu poleceń

Program `broc` dla Windows i Linuksa jest w [wydaniach](https://github.com/damiankozuszek/broccolino/releases). Domyślnie trzyma
wszystkie pliki na dysku; dysk wirtualny w Windows włącza opcja `--virtual` przy `broc init`.

```powershell
broc init C:\Pliki --server 192.168.1.10:7420 --key-file key.txt
broc watch C:\Pliki
```

Na serwerze jest jedno drzewo folderów. `broc init` łączy folder z całym drzewem albo, z opcją `--path`, tylko z jego częścią:

```powershell
broc init C:\Faktury --server 192.168.1.10:7420 --path Dom/Faktury --key-file key.txt
```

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
| Szyfrowanie | Noise `NNpsk0`, klucz 256 bitów; AES-GCM, a bez sprzętowego AES ChaCha20 | poufność i uwierzytelnienie bez certyfikatów |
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

## Czego brakuje

- **Sprawdzanie spójności** danych serwera i ich kopia zapasowa.
- Konta i osobne uprawnienia, szyfrowanie na dysku serwera, dysk wirtualny, aplikacje mobilne, wysyłanie plików przez panel.

## Kod

`chunk` bloki · `store` paczki · `meta` rewizje i reguły konfliktów · `net` szyfrowanie i ramki · `server` · `server/web` panel · `face` brokuł i kolory terminala ·
`client/scan` wykrywanie zmian · `client/push` · `client/pull` · `client/transfer` równoległość · `client/watch` ·
`bin/tray` ikona w Windows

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

Panel zawiera czcionkę [JetBrains Mono](https://github.com/JetBrains/JetBrainsMono) na licencji OFL 1.1 (`src/server/panel/OFL.txt`).
