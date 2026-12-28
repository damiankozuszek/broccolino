# Broccolino manual

[← README](../README.md)

## Installing the server

You need Docker with Compose. Copy [`compose.yaml`](../compose.yaml) to an empty directory on the server and run there:

```bash
docker compose up -d
```

Then open `http://SERVER_ADDRESS:7421` in the browser and create the administrator account: an e-mail and a password. Do it right
after the start, because the first person who opens the panel of a new server becomes its owner.

This works in the server's own network, by its IP address or local name. Through the internet, or when there already are files
without an account on the server, the panel also asks for the server key. It is in `data/key.txt`, and this shows it:

```bash
docker compose exec broccolino cat /data/key.txt
```

You will not need the key every day, but keep a copy of it in a safe place: it recovers the owner's account when the password is lost,
connects a [backup server](#backup-server), and gives access to the owner's files.

- **Update:** `docker compose pull && docker compose up -d`. With `:latest` in `image` the file never has to change.
- **A specific version:** put its number in `image`, e.g. `:0.5.0`, and run `docker compose up -d` again.
- **The data** is in `./data`. Another place can be set in `volumes`.
- **Firewall:** ports opened by Docker bypass `ufw`. To listen in one network only, write e.g.
  `"192.168.1.10:7420:7420"` in `ports`.

### Web panel

The panel works at `http://SERVER_ADDRESS:7421`. You sign in with your e-mail and password. It shows one tree of folders and
files: the arrow expands a folder in place, and its name opens it.

- **Language:** chosen from the settings of the browser. The avatar menu changes it. There are 16: English, Chinese (simplified), Czech, Dutch, French, German, Italian, Japanese, Polish, Portuguese (Brazil), Romanian, Slovak, Spanish, Swedish, Turkish and Ukrainian.
- **Selecting** works like in a file manager: a click selects, Ctrl and Shift select more, and a double click opens. On a phone
  a tap opens, holding selects, and dragging without lifting the finger takes in more items. The selected items can be shared,
  downloaded (as a ZIP), cut, copied or moved to the trash together.
- **Moving:** Ctrl+X, Ctrl+C and Ctrl+V, or dragging with the mouse onto a folder or a part of the path, also several items
  at once. Ctrl while dragging copies, and stopping over a collapsed folder expands it. You can also paste with the right
  button in an empty place of the list, and on a phone from the “+” menu. F2 renames. Nothing is replaced: a taken name gets
  `(2)`. A copy takes no more disk space on the server, but it counts towards the account limit.
- **The three dots** or the right mouse button: everything that can be done with a file or folder, also previous versions.
- **The plus**: a new Markdown or text file, a new folder and uploads. Files can also be dropped on the page, straight onto
  the chosen folder.
- **Viewing** uses the whole window. Esc returns to the list.
- **The editor** opens every text file, also without an extension. It recognizes over a hundred kinds by the name or content and
  colours the syntax, among others of PowerShell, bash, Python, Rust, Lisp and AutoLISP. The bar below the text changes the kind of
  the file, its encoding and line ends. Files in older encodings (Windows-1250, ISO-8859-2, CP852) and in UTF-16 are saved in
  the same encoding. Markdown also has a preview, also next to the text. Ctrl+S saves. If somebody changed the same file in
  the meantime, the panel says so and overwrites nothing.
- **PDF, Word, Excel and PowerPoint** open on the page, read-only, and are not sent to any outside service. PDF has search,
  links and going to a page, and only the viewed parts of a big file are downloaded. Sheets show the saved results, also from
  `.ods` files. Charts in sheets and presentations are not shown, and the layout may differ slightly from Office. Files from
  before 2007 (`.doc`, `.xls`, `.ppt`) and Office documents with a password have to be downloaded.
- **Unusual files:** `.odt` documents show the text only, ZIP archives a list of their content, and `.gz` is unpacked for
  viewing. Texts over 16 MB open in pieces, and other files as bytes.
- **Images:** the mouse wheel, a double click or a pinch zooms in, and a move sideways shows the next picture.
- **Uploads and downloads:** a panel in the corner shows the progress of each file and of everything. One file or all of them can
  be cancelled. Big files go in parts, so a broken connection does not take them back to zero while the browser tab is open.
- **The magnifying glass** searches the names of files and folders and the content of text files up to 8 MB (Markdown, TXT, CSV,
  code and similar). Letter case and accents do not matter. It does not look inside Word and PDF documents. In very big
  collections it searches for 10 seconds, from the newest files, and says when it did not get through all of them.
- **The avatar** in the top right corner: recent changes, shares, the trash, devices, password, theme (light, dark or like
  the system), language, and for administrators also accounts.
- After a restart of the server you have to sign in again. Removing port 7421 from `ports` turns the panel off.

### Access from the internet

Port 7421 does not encrypt traffic by itself, so expose it to the internet only through a proxy with HTTPS, e.g. Nginx Proxy
Manager:

- Forward the domain to `http://SERVER_ADDRESS:7421`.
- Turn on “Websockets Support”. The program on the computer then connects the same way, and port 7420 does not have to be open.
- Your own nginx configuration needs `proxy_http_version 1.1`, the `Upgrade` and `Connection` headers and
  `X-Forwarded-Proto`. The browser sends files in parts of 4 MB, so `client_max_body_size` has to be at least `5m`. For WebDAV
  it has to be larger than the largest file.

In the program enter the address of the domain, e.g. `https://files.example.com`. The variable `SSL_CERT_FILE` points to your own
certificate authority. At home the local address `192.168.1.10` is faster, because it bypasses the proxy.

### Backup server

A second computer can keep a copy of the whole server: files, accounts, shares, the trash and previous versions. It connects
to the main server like a device and gets every change within about a second. It holds one copy, in the same compressed
form, so it takes as much space as the main server. It needs no desktop, no open port and no account, only access to the address of
the main server.

**With Docker.** Copy [`compose.backup.yaml`](../compose.backup.yaml) to an empty directory on the second computer as
`compose.yaml` and put the address of the main server in it. Put the key of the main server in `data/key.txt`:

```bash
mkdir data
nano data/key.txt        # paste the key shown on the main server by: docker compose exec broccolino cat /data/key.txt
docker compose up -d
docker compose logs -f   # "the copy of … is up to date"
```

**Without Docker**, on any Linux: `broc-server` from `broccolino-linux-x86_64.tar.gz`, the key in `/srv/broccolino/key.txt`, and a
service in `/etc/systemd/system/broccolino-backup.service`, turned on by `systemctl enable --now broccolino-backup`:

```ini
[Service]
ExecStart=/usr/local/bin/broc-server --data /srv/broccolino --listen 127.0.0.1:7420 --copy-of 192.168.1.10:7420
Restart=always
RestartSec=5

[Install]
WantedBy=multi-user.target
```

The panel of the main server shows the state of the copy under Administration. If mail is set up, the server owner gets a
message when there has been no complete copy for over a day. After a break only what changed is copied. Update both servers together.

**When the main server is lost,** the copy takes its place:

1. Make sure that the old server does not start again. Two servers at once would accept different changes.
2. On the second computer run `docker compose down`, replace `compose.yaml` with the
   [ordinary one](../compose.yaml), keep the `data` directory and run `docker compose up -d`. Without Docker: remove
   `--copy-of` from the command and listen on `0.0.0.0:7420`.
3. Point the domain name, or the IP address of the old server, to this computer. The devices connect by themselves, and what did not get
   to the copy in time they send again. If the address has to change, disconnect the devices and connect them again.

To go back to a repaired main computer, make it a backup server of this one with an empty data directory, wait until the copy
is up to date, and change their places in the same way.

A live copy repeats deletions too. Files deleted or overwritten by mistake are in the trash and in previous versions, on both
servers, for as long as `--keep-deleted` and `--keep-versions` say.

### Accounts

Each account has its own files, history and trash. Nobody, not even an administrator, sees other people's files in the panel.

- **Creating:** an administrator adds an account in “Administration”. The owner of the account sets the password through a one-time link
  that works for 7 days. The link comes by e-mail if the server can send it, and the administrator can copy it anyway.
- **Space:** the limit covers current files and the trash, without previous versions. When it runs out, new files wait on
  the computer and the other changes go on synchronizing. The limit does not apply to administrators.
- **Rank:** an administrator can give and take away administrator rights. Nobody else can change or delete the account that
  was created first (the server owner).
- **Blocking and deleting:** blocking cuts off the panel and the devices at once, and the files stay on the server. Deleting
  removes them permanently.
- **A forgotten password:** the link on the sign-in page sends a message that works for an hour. This needs mail (SMTP) set up in
  “Administration”. Without mail an administrator gives the link, and the server owner uses the key from `key.txt`.
- **Devices:** after signing in, a computer gets a key of its own and does not remember the password. A single device is
  disconnected in the panel on the “Account” page. Changing the password does not disconnect devices.
- After 10 failed attempts, signing in to that address is stopped for a quarter of an hour.

### Sharing

Select files or folders and choose “Share”. First you decide who with, and then what you allow: viewing, downloading, editing
(with deleting), sharing further, and in folders also uploading new files.

**With another person on this server** – type a few letters of their name or their whole e-mail.

- A folder that may be viewed and downloaded appears at once among the files of that person, in the panel and on their computers.
  They can move or rename it on their side; nothing changes for the others.
- Single files, and folders without permission to download, are only in the panel, below the list of files.
- It takes up space only for the owner, also what others add.
- Deleting a file in the folder deletes it for everyone. It can be restored from the trash, also from the owner's trash.
- When a recipient deletes the whole folder, they give it up, and the files of the others stay. It is safer to do that
  with the button in the panel.
- When the owner deletes the folder or takes the access away, it disappears for the recipients.
- Changes that somebody has no permission for are not sent: changed files stay on the computer, and deleted ones come back.
- When sharing further you can give at most the rights you have. Taking them away from a person also takes them away from
  everyone after them.

**With a public link** – for everyone who gets the address. It works for 90 days, unless you enter another number or leave the field
empty (no expiry). When changing a link you see how many days are left; to renew an expired one, enter another number instead of 0.
You can add a password. The arrow next to “Copy link” gives separate addresses that open just the image in the browser or
download the file at once. The link also works after the file is renamed or moved on a computer. With only the right to
upload, a folder becomes a box people can drop files into without seeing what is inside.

Without the right to download, the panel gives neither a button nor the originals in a ZIP, but what is on the screen cannot be protected
from copying. “Shares” in the avatar menu shows everything you share with people and by links, and what is shared with you.

### Network drive (WebDAV)

Your own files can be connected as a drive without installing the program: in Windows Explorer, Finder, a file manager on Linux or
an application on a phone. In the panel, on the “Account” page, choose “Add access”. The panel gives the address
`https://files.example.com/dav/`, a user name and a separate password. The panel password does not work here.

- **Read-only:** with such a password nothing can be changed or deleted.
- Passwords that allow writing are safe for the files too: deleted ones go to the trash, and replaced ones stay in the version
  history.
- Each access can be removed separately. Changing the panel password does not turn them off, and blocking the account does.
- **Windows** connects only with an `https://` address. It also does not download files over 50 MB until
  `FileSizeLimitInBytes` in the registry is increased (`HKLM\SYSTEM\CurrentControlSet\Services\WebClient\Parameters`). For
  everyday work the desktop program is faster and more convenient.
- Files shared only for viewing in the panel do not appear on this drive.

The server does not support SMB. The files are stored in chunks, so it would need a second server with wide permissions,
and SMB should not be exposed to the internet anyway.

### The order of updates

First the server, then the devices. A newer server supports clients from the protocol version `MIN_PROTO`; a client that is too old
gets a clear message. Before changing the layout of the database the server saves a copy of it, `meta.db.layoutN`. An older version of
the program does not start on a newer database, so after such an update it is not enough to go back to the previous image. Restoring
the copy of the database also takes back all later changes of files, so this is a last resort.

**From 0.4.3 to 0.5:** if the image in `compose.yaml` ends in `:0.4`, change it to `:latest` or `:0.5`. Nothing else changes.

**From 0.4.2 to 0.4.3:** nothing has to be changed. Synchronization works with every 0.4 server, but the windows of the desktop
program (sharing, versions, the trash) and the account in the icon menu need a server in version 0.4.3.

**From 0.4.0 to 0.4.1:** accounts and shares carry over by themselves, and the server saves a copy of `accounts.db` beside it.
Existing programs go on working; connecting with an `https://` address needs the program in version 0.4.1.

**From 0.3 to 0.4:** after updating the server, open the panel and create an administrator account with the previous panel password
or the key. All current files belong to this account. Connected devices go on working without changes, also with an older program.
The 0.4 program does not connect with an older server.

**From 0.2 to 0.3:** libraries become the main folders of one tree, with their history and trash. Connected devices go on working
without changes. Names of libraries that differ only in letter case get `(2)`, and characters not allowed in Windows change to `_`.

## Desktop program

The program looks and works the same on all three systems. Download it from the
[releases](https://github.com/damiankozuszek/broccolino/releases):

| System | File | Needs |
|---|---|---|
| Windows | `Broccolino-client-….exe` | Windows 10 1809 or newer, no administrator rights |
| macOS | `Broccolino-client-….dmg` | macOS 11 or newer, Apple silicon or Intel |
| Debian, Ubuntu | `broccolino-client_…_amd64.deb` | Ubuntu 22.04, Debian 12 or newer: `sudo apt install ./broccolino-client_*.deb` |
| Other Linux | `broccolino-linux-x86_64.tar.gz` | glibc 2.35; unpack to a folder where it is to stay and start `broc-tray` |

The programs have no paid digital signature, so the system warns about an unknown publisher at the first start:

- **Windows:** “More info” → “Run anyway”.
- **macOS:** move Broccolino to Applications and open it. After the warning go to System Settings → Privacy & Security and choose
  “Open Anyway”.

In the configuration window enter the server address (e.g. `192.168.1.10` or `https://files.example.com`), your e-mail and password.
The program does not store the password, only the key of this computer. From then on it starts together with the system.

**The icon** in the notification area, the tray or the menu bar shows the account, the used space and the state of synchronization. A yellow dot
means checking for changes, and a red one a problem. The menu opens recent changes, shares, the trash, the panel in the
browser, the local folder and the configuration. A desktop without a tray, such as GNOME without an extension, does not show the icon: start
Broccolino again, and a window with the same content appears.

**In the file manager** the right mouse button on a file or folder from the server lets you share it or restore a previous version:

- **Windows:** the “Broccolino” item, in Windows 11 under “Show more options” (or Shift and the right button).
- **macOS:** Quick Actions in Finder. If they are missing, turn them on in System Settings → General → Login Items & Extensions.
- **Linux:** Scripts in GNOME Files (Nautilus), and the menu of Nemo and Dolphin.

**The language** follows the system. It can be changed in the configuration window, to any of the languages of the panel.

**Updates.** The program looks for a new version a minute after its start and every six hours, and tells about it. “Update to version …” in the
menu of the icon, and “Check for updates” in the configuration window, open the window of the update. After a click on “Update” the
program downloads the installer from GitHub to a temporary folder, checks it, installs it, starts again and removes what it downloaded.
Linux asks for the password of the administrator. “Skip this version” ends the reminders until the next one. A copy unpacked from an
archive has to be replaced by hand. `broc-tray --update` does the same from a script.

“Disconnect” in the configuration and uninstalling leave the downloaded files on the disk and change nothing on the server.

### Files on demand (Windows)

On Windows, Broccolino appears in Explorer with all the files from the server, but they take up space only when needed. On macOS and Linux
the folder always holds all the files.

- **A cloud:** the file is only on the server and takes up no space. It is downloaded when opened, so it needs a connection then.
- **A tick:** the file is also on the disk and opens without a network. Changes are sent by themselves.
- **“Always keep on this device”** in the menu of a file or folder downloads it for good, with what is added to the folder later.
- **“Free up space”** removes the content from the disk, and the file stays on the server.

**“Keep everything on this computer”** (in the configuration window) downloads everything, also what appears later. “Free up space”
then works as an exception. Turning the option off removes nothing from the disk.

Deleting a file with a cloud also deletes it from the server (it goes to the trash there), like any other file.

## Command line

The program `broc` for Windows, Linux and macOS is in the [releases](https://github.com/damiankozuszek/broccolino/releases). It keeps all
files on the disk; `--virtual` with `broc init` turns on files on demand in Windows. It speaks the language of the system too, and
`BROCCOLINO_LANG=en` changes that.

A known limit of Windows: if a program appends to a file whose content is not on the disk yet (e.g. a log), the first
attempt ends with error 1450. The file is then downloaded, and the next attempt succeeds.

```bash
broc init ~/Files --server 192.168.1.10:7420 --email me@example.com
broc watch ~/Files
```

There is one tree of folders on the server. `broc init` connects a folder with the whole tree or, with `--path`, only with a part of it:

```bash
broc init ~/Invoices --server 192.168.1.10:7420 --path Home/Invoices --email me@example.com
```

- The program asks for the password. In scripts `--password-file` replaces that, and `--key-file key.txt` connects with the
  server key to the files of the server owner.
- A missing folder on the server is created by `init`. One computer can have several such folders.
- When somebody deletes, moves or renames the folder given in `--path` on the server, the device reports an error and leaves its
  files alone. To connect them again, delete the `.broccolino` directory from their folder and use `broc init`; files that
  the server already has are not sent again.

### Synchronization in the background

```bash
broc autostart ~/Files
```

From then on the folder synchronizes without an open window, also after signing in again. It needs `broc-tray` next to `broc`. You can
add several folders. `broc autostart` shows the list, and `broc autostart ~/Files --off` turns a folder off.

A Linux computer without a desktop: a user service in `~/.config/systemd/user/broccolino.service`, turned on by
`systemctl --user enable --now broccolino` (works without signing in after `loginctl enable-linger`):

```ini
[Service]
ExecStart=/usr/bin/broc watch %h/Files
Restart=always
RestartSec=30

[Install]
WantedBy=default.target
```

`broc sync FOLDER` synchronizes once. Without Docker the server is started with `broc-server --data FOLDER`.

## Versions and trash

```bash
broc versions ~/Files/report.docx
broc restore ~/Files/report.docx --version 123
broc trash ~/Files
broc restore ~/Files/Contracts
broc empty-trash ~/Files
```

- Deleted files and replaced versions are kept for 30 days each. The time is changed in `command` in `compose.yaml`.
- The commands work next to a running `broc watch`. Restored files go to all devices.
- Restoring an older version does not delete the current one: it stays in the history too.
- A rename or a move does not go to the trash, and the history follows the file.
- `broc restore FOLDER` restores everything in the trash under that path. The trash does not remember empty folders.
- The trash is common to all devices; `broc` shows and empties the part from the connected folder, and the panel from the viewed one.
  Emptying also deletes the versions of these files from before renames.

The server frees space an hour after the start and then once a day (`--clean-now`: at once). A pack is rewritten when at least
1/4 of its content is garbage. Chunks sent in the last 48 hours are protected until the server restarts. After the clock jumps
by over a week, one cleaning of the history is skipped.

## How it works

| Element | Solution | What for |
|---|---|---|
| Splitting files | FastCDC, chunks of 256 KB – 4 MB (1 MB on average), BLAKE3 | a change in a big file sends only its surroundings |
| Network | one question “what don't you have?”, then a stream of chunks on up to 4 connections | the number of files does not multiply network delays |
| Uploading | the file is read once; hashing and sending go at the same time through a 32 MB queue | the network does not wait for the whole file to be hashed |
| Moves | recognized by the file identifier, size and time | a 50 GB folder is renamed without reading its content |
| Receiving | new and moved folders are put in place in one operation | moving files one by one was the slowest stage |
| Encryption | Noise `NNpsk0`, a separate 256-bit key for each device; AES-GCM, or ChaCha20 without hardware AES | confidentiality and authentication without certificates |
| Compression | zstd, only when a sample of the chunk compresses | photos and video lose no time |
| Data on the server | packs of up to 1 GB, only appended to | no millions of small files and separate fsyncs |
| Metadata | SQLite, one tree, each change gets the next revision number | the client asks “what is new since N?” |
| Notifications | an open connection, the server sends small changes with their content by itself | no polling |
| Few rounds | the question about changes goes in the greeting; files up to 64 KB travel with the list of changes, and up to 256 KB together with the commit | it matters with long delays |

### Guarantees

- A commit happens after the chunks it points to are safely written.
- The server accepts a change only from a client that knew the current version of the file. Otherwise it is a conflict.
- In a conflict the version from the server keeps its name, and the local one gets the name `… (conflict DEVICE date)`.
- A file counts as unchanged only with the same size, time and identifier in the file system.
- An edit wins over a deletion.
- A file is replaced atomically, after checking the hashes of all chunks.
- An unreadable directory or file is never treated as deleted.
- The client refuses to work when the server was swapped or no longer has the connected folder. When a backup server has taken over, the
  client compares everything and sends again what is missing there.
- Paths cannot differ only in letter case (on Linux and macOS the second one gets a name as in a conflict); each entry lies in an
  existing directory.

### What is not synchronized

`Thumbs.db`, `desktop.ini`, `.DS_Store`, Office locks `~$*`, links, file permissions. A change of the modification time alone
is not sent.

## Code

`chunk` chunks · `store` packs · `meta` revisions and conflict rules · `net` encryption and frames · `accounts` accounts and mail ·
`server` · `server/mirror` backup server · `server/web` panel · `server/dav` WebDAV · `server/search` search · `face` the broccoli and colours of the terminal ·
`i18n` languages · `client/scan` finding changes · `client/push` · `client/pull` · `client/transfer` parallel transfers ·
`client/watch` · `client/rejoin` after a server failure · `client/update` new versions · `client/cloud` files on demand · `client/autostart`, `client/explorer`, `client/filemenu` ties with the system ·
`gui` windows and the icon

```bash
cargo test
cargo test chaos_many -- --ignored
python tools/bench.py target/release
```

`BROC_TRACE=1` before `broc sync` prints the time of each stage. `cargo build --no-default-features` builds only the server and
`broc`, without the windows. `BROCCOLINO_PICTURES=folder cargo test gui::tests` draws all the windows to files.

A note on NTFS: several threads moving files to **the same** folder work about 36 times slower than threads with
separate folders. That is why operations on many files go through `util::par_by_dir`.

Measuring through a simulated internet (RTT 30 ms, 100 Mb/s; without packet loss and TCP slow start):

```bash
cargo build --release --examples --bins
python tools/bench_wan.py target/release target/release/examples/netsim 30 100
```

The `chaos` tests change files at random on three devices and check that the trees have converged and no content was lost.
Changing the parameters in `chunk.rs` breaks deduplication with existing data.

### Adding a language

All texts are in English in the code. A translation is one file, `src/lang/pl.json` for Polish, added to the list in `src/i18n.rs`.
`cargo test i18n` lists the missing texts. The panel and the desktop program both use it.

[MIT](../LICENSE). The panel and the program contain the font [JetBrains Mono](https://github.com/JetBrains/JetBrainsMono) under the OFL 1.1
(`src/server/panel/OFL.txt`), and the panel an editor with the CodeMirror and markdown-it libraries (`src/server/panel/LICENSES.txt`), put
together by `python tools/editor/build.py`. The cards in the README are drawn by `python tools/readme.py`.
