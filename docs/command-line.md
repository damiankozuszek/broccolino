# Command line

[← All documentation](manual.md)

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

## Synchronization in the background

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
