# Broccolino

Silnik synchronizacji plików: serwer (`broc-server`) i klient (`broc`). Priorytety: nie zgubić danych, a potem szybkość.

**Stan: wczesna wersja. Nie używaj jej jeszcze jako jedynej kopii ważnych plików.**

## Uruchomienie

```powershell
cargo build --release
broc-server --data D:\broccolino
broc init C:\Pliki --server 192.168.1.10:7420 --library dom --key-file key.txt
broc watch C:\Pliki
```

`key.txt` powstaje w katalogu danych serwera przy pierwszym starcie; skopiuj go na urządzenia. Kto ma klucz, ma pełny dostęp.
`broc sync FOLDER` synchronizuje raz. Binaria trafiają do katalogu z `.cargo/config.toml`.

## Wersje i kosz

```powershell
broc versions C:\Pliki\raport.docx
broc restore C:\Pliki\raport.docx --version 123
broc trash C:\Pliki
broc restore C:\Pliki\Umowy
broc empty-trash C:\Pliki
```

- Usunięte pliki i zastąpione wersje są trzymane po 30 dni. Zmiana: `broc-server --keep-deleted 90 --keep-versions 14`.
- Polecenia działają obok trwającego `broc watch`. Przywrócone pliki trafiają na wszystkie urządzenia.
- Przywrócenie starszej wersji nie kasuje obecnej: ona też zostaje w historii.
- Zmiana nazwy lub przeniesienie nie trafia do kosza, a historia idzie za plikiem.
- `broc restore FOLDER` przywraca wszystko, co jest w koszu pod tą ścieżką. Pustych folderów kosz nie pamięta.
- Kosz jest wspólny dla całej biblioteki; opróżnia go każdy, kto ma klucz.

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
| Metadane | SQLite, każda zmiana dostaje kolejny numer rewizji | klient pyta „co nowego od N?" |
| Powiadomienia | otwarte połączenie, serwer sam wysyła małe zmiany z treścią | brak odpytywania |
| Mało rund | pytanie o zmiany idzie w powitaniu; pliki do 64 KB jadą z listą zmian, a do 256 KB łącznie z commitem | liczy się przy dużych opóźnieniach |

### Gwarancje

- Commit następuje po trwałym zapisaniu bloków, na które wskazuje.
- Serwer przyjmuje zmianę tylko od klienta, który znał aktualną wersję pliku. Inaczej jest konflikt.
- Przy konflikcie wersja z serwera zostaje pod swoją nazwą, a lokalna dostaje nazwę `… (konflikt URZĄDZENIE data)`.
- Edycja wygrywa z usunięciem.
- Plik jest podmieniany atomowo, po sprawdzeniu hashy wszystkich bloków.
- Nieczytelny katalog lub plik nigdy nie jest traktowany jako usunięty.
- Klient odmawia pracy, gdy serwer ma starsze dane albo jest inną biblioteką.
- Ścieżki nie mogą różnić się samą wielkością liter; każdy wpis leży w istniejącym katalogu.

### Czego nie synchronizuje

`Thumbs.db`, `desktop.ini`, `.DS_Store`, blokady Office `~$*`, dowiązania, uprawnienia plików.
Zmiana samego czasu modyfikacji nie jest przesyłana.

## Czego brakuje

- **Sprawdzanie spójności** danych serwera i ich kopia zapasowa.
- Konta i osobne uprawnienia, szyfrowanie na dysku serwera, dysk wirtualny, aplikacje, WWW.

## Kod

`chunk` bloki · `store` paczki · `meta` rewizje i reguły konfliktów · `net` szyfrowanie i ramki · `server` ·
`client/scan` wykrywanie zmian · `client/push` · `client/pull` · `client/transfer` równoległość · `client/watch`

```powershell
cargo test
cargo test chaos_many -- --ignored
python tools/bench.py C:\Users\user\broccolino-target\release
```

`BROC_TRACE=1` przed `broc sync` wypisuje czas każdego etapu.

Uwaga na NTFS: kilka wątków przenoszących pliki do **tego samego** folderu działa ok. 36 razy wolniej niż wątki
z osobnymi folderami. Dlatego operacje na wielu plikach idą przez `util::par_by_dir`.

Pomiar przez symulowany internet (RTT 30 ms, 100 Mb/s; bez strat pakietów i rozpędzania TCP):

```powershell
cargo build --release --examples --bins
python tools/bench_wan.py C:\Users\user\broccolino-target\release C:\Users\user\broccolino-target\release\examples\netsim.exe 30 100
```

Testy `chaos` losowo zmieniają pliki na trzech urządzeniach i sprawdzają, że drzewa się zeszły i żadna treść nie zginęła.
Zmiana parametrów w `chunk.rs` psuje deduplikację z istniejącymi danymi.
