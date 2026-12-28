<p align="center"><img src="docs/img/hero.svg" width="100%" alt="Broccolino: your files on your server"></p>

<p align="center">
<a href="#get-started"><img src="docs/img/b-start.svg" alt="Get started"></a>
<a href="https://github.com/damiankozuszek/broccolino/releases/latest"><img src="docs/img/b-download.svg" alt="Download"></a>
<a href="docs/manual.md"><img src="docs/img/b-manual.svg" alt="Documentation"></a>
<a href="#to-do"><img src="docs/img/b-to-do.svg" alt="To do"></a>
</p>

Broccolino keeps the files of a family, a team or a company on **your own server** instead of somebody else's cloud. You open them in the
browser or in an ordinary folder on the computer, and share them with people or by a link.

<p align="center"><img src="docs/img/files.png" width="49%" alt="Files in the web panel"> <img src="docs/img/own-look.png" width="49%" alt="The same panel with the logo and colours of a company"></p>

<p align="center"><img src="docs/img/features.svg" width="100%" alt="Speed: a change in a big file sends only the changed piece. Programs for Windows, macOS and Linux with the same look. A web panel with an editor, documents, trash and search. Sharing with people and by links. Your own look: the name, logo and colours of your company. Encrypted connections and separate accounts."></p>

> [!TIP]
> This is an early version. Do not keep the only copy of important files in it yet.

<a id="get-started"></a>
<p><img src="docs/img/start.svg" width="100%" alt="Get started"></p>

No experience is needed: every step says what to type, what to click and what you should see.

| Step | | |
|---|---|---|
| **1** | [**Install the server**](docs/1-server.md) | one file and one command, then your first account |
| **2** | [Reach it from anywhere](docs/2-internet.md) | a domain and HTTPS; skip it if you only need the files at home |
| **3** | [**Set it up and add people**](docs/3-setup.md) | mail, users, your own logo and colours |
| **4** | [**Install the program on computers**](docs/4-computers.md) | Windows, macOS and Linux |
| **5** | [Add a backup server](docs/5-backup.md) | a second computer with an always current copy |
| **6** | [Keep it up to date](docs/6-updates.md) | one command on the server, one click on a computer |

In a hurry, with Docker already there? Copy [`compose.yaml`](compose.yaml) to an empty directory, run `docker compose up -d` and open
`http://SERVER_ADDRESS:7421`.

<a id="documentation"></a>
<p><img src="docs/img/manual.svg" width="100%" alt="Documentation"></p>

| | |
|---|---|
| [**Using Broccolino**](docs/using.md) | web panel, sharing, the program on the computer, network drive |
| [**Administration**](docs/administration.md) | accounts, appearance, settings of the server, notes on versions |
| [**Command line**](docs/command-line.md) | for scripts and computers without a desktop |
| [**What is new**](CHANGELOG.md) | changes in each version |
| [**How it works**](docs/technical.md) | design, guarantees, building from source |

The panel and the program speak 16 languages, chosen by the settings of the system: English, 简体中文, Čeština, Nederlands, Français, Deutsch,
Italiano, 日本語, Polski, Português (Brasil), Română, Slovenčina, Español, Svenska, Türkçe and Українська.

<a id="to-do"></a>
<p><img src="docs/img/to-do.svg" width="100%" alt="To do"></p>

- [ ] Checking the consistency of the data on the server
- [ ] Encrypting the data on the server disk
- [ ] Mobile applications

[MIT](LICENSE)
