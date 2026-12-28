<p align="center"><img src="docs/img/hero.svg" width="100%" alt="Broccolino: your files on your server"></p>

<p align="center">
<a href="#server"><img src="docs/img/b-server.svg" alt="Server"></a>
<a href="#programs"><img src="docs/img/b-programs.svg" alt="Programs"></a>
<a href="docs/manual.md"><img src="docs/img/b-manual.svg" alt="Manual"></a>
<a href="#to-do"><img src="docs/img/b-to-do.svg" alt="To do"></a>
</p>

<p align="center"><img src="docs/img/features.svg" width="100%" alt="Speed: a change in a big file sends only the changed piece. Programs for Windows, macOS and Linux with the same look. A web panel with an editor, documents, trash and search. Sharing with people and by links. A WebDAV network drive. Encrypted connections and separate accounts."></p>

> [!TIP]
> This is an early version. Do not keep the only copy of important files in it yet.

<a id="server"></a>
<p><img src="docs/img/server.svg" width="100%" alt="Installing the server"></p>

You need Docker with Compose. Copy [`compose.yaml`](compose.yaml) to an empty directory on the server and run there:

```bash
docker compose up -d
```

Then open `http://SERVER_ADDRESS:7421` in the browser and create the administrator account: an e-mail and a password. To update: `docker compose pull && docker compose up -d`.

A second computer, also one without a desktop, can keep [an always current copy](docs/manual.md#backup-server) of the whole server.

Expose the panel to the internet only [through a proxy with HTTPS](docs/manual.md#access-from-the-internet).

<a id="programs"></a>
<p><img src="docs/img/programs.svg" width="100%" alt="Programs for the computer"></p>

Download the installer from the [releases](https://github.com/damiankozuszek/broccolino/releases), run it and sign in with your e-mail.

| System | File |
|---|---|
| Windows 10 and 11 | `Broccolino-client-….exe` |
| macOS 11 and newer | `Broccolino-client-….dmg` |
| Debian and Ubuntu | `broccolino-client_…_amd64.deb` |
| Other Linux | `broccolino-linux-x86_64.tar.gz` |

A folder with your files from the server appears on the computer. The right mouse button shares a file or restores its previous
version. When a new version of the program comes out, one click installs it. On Windows, files take up space only once you open them. The panel and the programs speak 16 languages,
chosen by the settings of the system: English, 简体中文, Čeština, Nederlands, Français, Deutsch, Italiano, 日本語, Polski,
Português (Brasil), Română, Slovenčina, Español, Svenska, Türkçe and Українська.

<p><img src="docs/img/manual.svg" width="100%" alt="Manual"></p>

| Topic | |
|---|---|
| [Web panel](docs/manual.md#web-panel) | files, moving, editor, PDF and Office, search |
| [Backup server](docs/manual.md#backup-server) | an always current copy, and what to do after a failure |
| [Accounts](docs/manual.md#accounts) | users, space limits, passwords |
| [Sharing](docs/manual.md#sharing) | with people and by public links |
| [Desktop program](docs/manual.md#desktop-program) | Windows, macOS and Linux |
| [Network drive](docs/manual.md#network-drive-webdav) | WebDAV without installing the program |
| [Command line](docs/manual.md#command-line) | for scripts and servers |
| [Versions and trash](docs/manual.md#versions-and-trash) | getting files back |
| [How it works](docs/manual.md#how-it-works) | design and guarantees |

<a id="to-do"></a>
<p><img src="docs/img/to-do.svg" width="100%" alt="To do"></p>

- [ ] Checking the consistency of the data on the server
- [ ] Encrypting the data on the server disk
- [ ] Mobile applications

[MIT](LICENSE)
