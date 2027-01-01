# What is new

How to update: [step 6 of the guide](https://github.com/damiankozuszek/broccolino/blob/main/docs/6-updates.md). You update the main server;
the backup server follows by itself, and the programs on computers offer their own update.

## 0.5.7

- **The backup server updates itself.** It takes the version of the main server, downloads it from GitHub, checks it and starts again. If the new version
  does not start, the previous one goes on copying. Only the main server has to be updated by hand now. `--no-updates` turns this off.
- Administration shows the version of the backup server and why an update did not succeed.
- A copy made by a newer version that an older program could not read does not start as the main server, and says what to do.

Update the backup server by hand for the last time, after the main one: `docker compose pull && docker compose up -d`.

## 0.5.6

- **PDF files are drawn by the server**, with an engine written in Rust. The browser gets only the part of the page that is on the screen, in exactly
  the points of the screen. Drawings of hundreds of megabytes open in a moment, pages appear many times faster, and the picture is sharp at every zoom.
  The drawing runs in a separate process with limits of time and memory, so a damaged file cannot stop the server. Documents with a password and those
  that the server cannot read are still opened by the browser.
- The zoom of a PDF goes from 1% to tens of thousands of percent.
- PDF pages lie on a table without edges: they can be moved anywhere, and the wheel zooms at the pointer also beside the pages. A click on the percentage
  brings them back.

## 0.5.5

- In a PDF file you choose the layout (all pages in a strip or one at a time), what the left mouse button does (moves the page or selects text) and what
  the wheel does (scrolls or zooms).
- The program no longer reminds about a new version of the server after the server was updated, and offers its own update again. Programs 0.5.3 and
  0.5.4 offer this version as soon as the server has it.
- After an update the reminder disappears within a few minutes instead of an hour.

## 0.5.4

- Documents and sheets open at 100% instead of being enlarged to the width of the window. A page wider than the window is still made smaller to fit.
- A network drive (WebDAV) can be connected with the e-mail and password of the account. Separate passwords stay for those who want them.
- The web panel shows the version of the server, in the menu under your picture and in Administration.

## 0.5.3

- **Your own look.** An administrator can change the name, logo, icon, colours and default theme in Administration → Appearance. They are used in the
  panel, in e-mails and in the program on computers.
- **Pictures of people.** Everyone can choose another drawn person or their own photograph on the Account page. The first little people are back.
- **Updates in the right order.** The program on a computer takes the version that its server has. Administrators are told about a new version of
  the server, with a link to what is new.
- **A guide step by step**, from installing the server to the backup server.

Update the main server before the backup server: a newer backup server does not connect with an older main one.
