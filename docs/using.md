# Using Broccolino

[← All documentation](manual.md)

For everyone who has an account. [Web panel](#web-panel) · [Sharing](#sharing) · [Desktop program](#desktop-program) · [Files on demand](#files-on-demand-windows) · [Network drive](#network-drive-webdav)

## Web panel

Open the address you got from the administrator, e.g. `https://files.example.com`. You sign in with your e-mail and password. It shows one tree of folders and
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
  links and going to a page. Its pages are drawn by the server, and only the part seen on the screen is sent, so big drawings open quickly
  and stay sharp at every zoom. PDF files with a password or over 1 GB are opened by the browser itself. Icons next to the zoom choose the
  layout (all pages in a strip or one at a time), what the left mouse button does (moves the page or selects text) and what the wheel does (scrolls or
  zooms). The browser remembers the choice. Ctrl with the wheel always zooms, and Shift with the left button always selects. With a mouse the pages can be moved and zoomed anywhere, also out of sight; a click on the percentage brings them back. Sheets show the saved results, also from
  `.ods` files. Documents open at 100%, and smaller only
  when the window is narrower than the page. Charts in sheets and presentations are not shown, and the layout may differ slightly from Office. Files from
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
  the system), language, the version of the server, and for administrators also accounts.
- **Your picture** can be changed on the “Account” page: another drawing, or a photograph, of which you choose a part. People you share files with see it.
- After a restart of the server you have to sign in again.

## Sharing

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

## Desktop program

Installing: [step 4](4-computers.md).

**The icon** in the notification area, the tray or the menu bar shows the account, the used space and the state of synchronization. A yellow dot
means checking for changes, and a red one a problem. The menu opens recent changes, shares, the trash, the panel in the
browser, the local folder and the configuration. A desktop without a tray, such as GNOME without an extension, does not show the icon: start
Broccolino again, and a window with the same content appears.

**In the file manager** the right mouse button on a file or folder from the server lets you share it or restore a previous version:

- **Windows:** the “Broccolino” item, in Windows 11 under “Show more options” (or Shift and the right button).
- **macOS:** Quick Actions in Finder. If they are missing, turn them on in System Settings → General → Login Items & Extensions.
- **Linux:** Scripts in GNOME Files (Nautilus), and the menu of Nemo and Dolphin.

**The language** follows the system. It can be changed in the configuration window, to any of the languages of the panel.

**Updates.** The program takes the version that its server has. It asks the server a minute after its start and every hour, and tells when there is something to
install. Administrators are also told about a new version of the server. “Update to version …” in the
menu of the icon, and “Check for updates” in the configuration window, open the window of the update. After a click on “Update” the
program downloads the installer from GitHub to a temporary folder, checks it, installs it, starts again and removes what it downloaded.
Linux asks for the password of the administrator. “Skip this version” ends the reminders until the next one. A copy unpacked from an
archive has to be replaced by hand. `broc-tray --update` does the same from a script.

“Disconnect” in the configuration and uninstalling leave the downloaded files on the disk and change nothing on the server.

## Files on demand (Windows)

On Windows, Broccolino appears in Explorer with all the files from the server, but they take up space only when needed. On macOS and Linux
the folder always holds all the files.

- **A cloud:** the file is only on the server and takes up no space. It is downloaded when opened, so it needs a connection then.
- **A tick:** the file is also on the disk and opens without a network. Changes are sent by themselves.
- **“Always keep on this device”** in the menu of a file or folder downloads it for good, with what is added to the folder later.
- **“Free up space”** removes the content from the disk, and the file stays on the server.

**“Keep everything on this computer”** (in the configuration window) downloads everything, also what appears later. “Free up space”
then works as an exception. Turning the option off removes nothing from the disk.

Deleting a file with a cloud also deletes it from the server (it goes to the trash there), like any other file.

## Network drive (WebDAV)

Your own files can be connected as a drive without installing the program: in Windows Explorer, Finder, a file manager on Linux or
an application on a phone. The address is on the “Account” page of the panel, for example
`https://files.example.com/dav/`. Sign in with your e-mail and the password of your account.

- **A separate password** is worth creating for another person's computer or a phone that is easy to lose: whoever finds it gets the files, but not
  the account. It can allow only reading, and each one can be removed separately.
- After the password of the account is changed, drives that used it ask for the new one. Separate passwords keep working.
- Programs send the password with every request, so outside your own network use only an `https://` address.
- Deleted files go to the trash, and replaced ones stay in the version history.
- **Windows** connects only with an `https://` address. It also does not download files over 50 MB until
  `FileSizeLimitInBytes` in the registry is increased (`HKLM\SYSTEM\CurrentControlSet\Services\WebClient\Parameters`). For
  everyday work the desktop program is faster and more convenient.
- Files shared only for viewing in the panel do not appear on this drive.

The server does not support SMB. The files are stored in chunks, so it would need a second server with wide permissions,
and SMB should not be exposed to the internet anyway.
