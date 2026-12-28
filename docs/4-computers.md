# 4. Install the program on computers

The program puts the files from the server in an ordinary folder on the computer and keeps both sides the same. Everyone installs it on
their own computers and signs in with their own account. On a phone the panel in the browser is enough.

### Download

Take the file for your system from the [latest release](https://github.com/damiankozuszek/broccolino/releases/latest):

| System | File | Needs |
|---|---|---|
| Windows | `Broccolino-client-….exe` | Windows 10 1809 or newer, no administrator rights |
| macOS | `Broccolino-client-….dmg` | macOS 11 or newer, Apple silicon or Intel |
| Debian, Ubuntu | `broccolino-client_…_amd64.deb` | Ubuntu 22.04, Debian 12 or newer |
| Other Linux | `broccolino-linux-x86_64.tar.gz` | glibc 2.35 |

### Install

The program has no paid digital signature, so the system warns about an unknown publisher at the first start.

- **Windows:** run the file. In the warning choose “More info” → “Run anyway”.
- **macOS:** open the file, move Broccolino to Applications and start it. After the warning go to System Settings → Privacy &
  Security and choose “Open Anyway”.
- **Debian, Ubuntu:** `sudo apt install ./broccolino-client_*.deb`, then start Broccolino from the menu.
- **Other Linux:** unpack the archive to a folder where it is to stay, and start `broc-tray`.

### Connect

<img src="img/program.png" width="420" alt="The window with the server address, e-mail, password and folder">

1. **Server address:** `192.168.1.10` in the same network, or `https://files.example.com` if you did step 2.
2. **E-mail and password:** the same as in the browser.
3. **Folder:** where the files should be. The proposed one is fine.
4. Click **Connect**.

From then on the program starts together with the system. Its icon is next to the clock (in the menu bar on a Mac): a yellow
dot means that it is checking for changes, and a red one that something needs attention.

### Everyday use

- Put a file in the folder, and it is on the server and on your other computers.
- On **Windows** all files are visible, but take up space only after they are opened. A cloud means “only on the server”, a tick “also on this
  computer”. “Always keep on this device” in the menu of a folder downloads it for good.
- The **right mouse button** on a file shares it or restores its previous version.

More: [Using Broccolino](using.md#desktop-program).

---

[← 3. Set it up and add people](3-setup.md) · [All steps](../README.md#get-started) · [5. Add a backup server →](5-backup.md)
