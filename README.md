<p align="center"><img src="docs/img/hero.svg" width="100%" alt="Broccolino: Twoje pliki na Twoim serwerze"></p>

<p align="center">
<a href="#instalacja"><img src="docs/img/p-instalacja.svg" alt="Instalacja"></a>
<a href="#windows"><img src="docs/img/p-windows.svg" alt="Windows"></a>
<a href="docs/instrukcja.md"><img src="docs/img/p-instrukcja.svg" alt="Instrukcja"></a>
<a href="#plany"><img src="docs/img/p-plany.svg" alt="Lista zadań"></a>
</p>

<p align="center"><img src="docs/img/mozliwosci.svg" width="100%" alt="Szybkość: zmiana w dużym pliku wysyła tylko zmieniony fragment. Dysk wirtualny w Windows. Panel WWW z edytorem Markdown, koszem, wersjami i wyszukiwaniem. Udostępnianie osobom i linkiem. Dysk sieciowy WebDAV. Szyfrowane połączenia i osobne konta."></p>

> [!TIP]
> To wczesna wersja. Nie trzymaj w niej jeszcze jedynej kopii ważnych plików.

<a id="instalacja"></a>
<p><img src="docs/img/instalacja.svg" width="100%" alt="Instalacja serwera"></p>

Potrzebny jest Docker z Compose. Skopiuj [`compose.yaml`](compose.yaml) do pustego katalogu na serwerze i uruchom w nim:

```bash
docker compose up -d
docker compose exec broccolino cat /data/key.txt
```

Drugie polecenie pokazuje klucz serwera. Podaj go w panelu `http://ADRES_SERWERA:7421`, zakładając konto administratora,
i zachowaj jego kopię. Aktualizacja to `docker compose pull && docker compose up -d`.

Do internetu wystawiaj panel tylko [przez proxy z HTTPS](docs/instrukcja.md#dostęp-z-internetu).

<a id="windows"></a>
<p><img src="docs/img/windows.svg" width="100%" alt="Program dla Windows"></p>

Pobierz `Broccolino-client-….exe` z [wydań](https://github.com/damiankozuszek/broccolino/releases), uruchom i zaloguj się swoim
e-mailem. W Eksploratorze pojawi się dysk ze wszystkimi plikami. „Zawsze zachowuj na tym urządzeniu” trzyma wybrane także
bez internetu. Prawym przyciskiem udostępnisz plik albo przywrócisz jego poprzednią wersję.

<p><img src="docs/img/instrukcja.svg" width="100%" alt="Instrukcja"></p>

| Temat | |
|---|---|
| [Panel WWW](docs/instrukcja.md#panel-www) | pliki, przenoszenie, edytor, podgląd PDF i Office, wyszukiwanie |
| [Konta](docs/instrukcja.md#konta) | użytkownicy, limity miejsca, hasła |
| [Udostępnianie](docs/instrukcja.md#udostępnianie) | osobom i linkiem publicznym |
| [Dysk sieciowy](docs/instrukcja.md#dysk-sieciowy-webdav) | WebDAV bez instalowania programu |
| [Wiersz poleceń](docs/instrukcja.md#klient-w-wierszu-poleceń) | Windows i Linux |
| [Wersje i kosz](docs/instrukcja.md#wersje-i-kosz) | odzyskiwanie plików |
| [Jak to działa](docs/instrukcja.md#jak-to-działa) | budowa i gwarancje |

<a id="plany"></a>
<p><img src="docs/img/plany.svg" width="100%" alt="Lista zadań"></p>

- [ ] Tworzenie kopii zapasowej serwera i odzyskiwanie z niej
- [ ] Sprawdzanie spójności danych na serwerze
- [ ] Szyfrowanie danych na dysku serwera
- [ ] Aplikacje mobilne

[MIT](LICENSE)
