# How it works

[← All documentation](manual.md)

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

## Guarantees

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

## What is not synchronized

`Thumbs.db`, `desktop.ini`, `.DS_Store`, Office locks `~$*`, links, file permissions. A change of the modification time alone
is not sent.

## Code

`chunk` chunks · `store` packs · `meta` revisions and conflict rules · `net` encryption and frames · `accounts` accounts and mail ·
`server` · `server/mirror` backup server · `server/renew` its updates · `server/web` panel · `server/dav` WebDAV · `server/search` search · `look`, `palette` own name, pictures and colours · `face` the broccoli and colours of the terminal ·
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
