# Administration

[← All documentation](manual.md)

[Accounts](#accounts) · [Appearance](#appearance) · [Settings of the server](#settings-of-the-server) · [Notes on versions](#notes-on-versions)

## Accounts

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

## Appearance

- **Name:** up to 40 characters. It is in the panel, in e-mails and in the program. Only the installer, its entry in the system and
  the names of folders on computers stay “Broccolino”.
- **Logo:** on the sign-in page. A second one can be given for the dark theme. Any kind of picture the browser can show is fine; it is made smaller before sending.
- **Icon:** at the top of the page, in the browser tab, and next to the clock and in the windows of the program. A simple square sign is the most
  readable at that size.
- **Colours:** the main one is for buttons and highlights, and the other one tints the background and the texts. All the other colours are
  computed from these two, for the light and the dark theme, with enough contrast for reading.
- **Theme:** light, dark or like the system, for people who have not chosen one themselves.
- The program on computers takes over the look when it starts and then as it checks the account. It uses the look of the server its first folder is connected with.

## Settings of the server

They are in `compose.yaml`. After a change run `docker compose up -d`.

- **The place for the data:** the left side of `./data:/data` in `volumes`. To move existing data, stop the server with `docker compose down`, move the
  whole directory and start again.
- **How long deleted files and previous versions are kept:** the number of days after `--keep-deleted` and `--keep-versions` in `command`.
- **Firewall:** ports opened by Docker bypass `ufw`. To listen in one network only, write e.g. `"192.168.1.10:7420:7420"` in `ports`.
- **Turning the panel off:** remove port 7421 from `ports`.
- **Without Docker:** `broc-server --data FOLDER`.

| In the data directory | |
|---|---|
| `packs` | the content of the files, compressed |
| `meta.db`, `spaces` | names, versions and the trash |
| `accounts.db` | accounts, devices and shares |
| `look.db` | the name, logo, colours and pictures of people |
| `program` | only on a backup server: the program it has downloaded |
| `key.txt` | the [server key](1-server.md#save-the-server-key) |

Do not copy this directory while the server is running, because the copy may be damaged. A [backup server](5-backup.md) makes a safe one.

## Notes on versions

First the server, then the devices. A newer server supports clients from the protocol version `MIN_PROTO`; a client that is too old
gets a clear message. Before changing the layout of the database the server saves a copy of it, `meta.db.layoutN`. An older version of
the program does not start on a newer database, so after such an update it is not enough to go back to the previous image. Restoring
the copy of the database also takes back all later changes of files, so this is a last resort.

**From 0.5.6 to 0.5.7:** update the backup server by hand for the last time. From then on it takes the version of the main server by itself.

**From 0.5.2:** update the main server before the backup server. A newer backup server does not connect with an older main one. The name, colours and pictures
get to the copy only when both are up to date.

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
