# 6. Keep it up to date

You update **only the main server**. The backup server and the programs on computers then take the same version: the backup server by itself,
the programs after one click. They do not wait for each other, and a newer server works with older programs.

### How you find out

When there is a new version of the server, the program on an **administrator's** computer tells about it. Click its icon, choose “New version of the server” and then “What is new”:
the page says what is new. The version that the server has now is at the bottom of the menu under your picture in the web panel. The list of all changes is [here](../CHANGELOG.md).

### The main server

In the directory with `compose.yaml`:

```bash
docker compose pull && docker compose up -d
```

It takes a few seconds, and the files stay where they are. People have to sign in to the panel again.

The line `image` in `compose.yaml` decides which versions you get:

| Ending | Meaning |
|---|---|
| `:0.5` | all fixes of version 0.5; the number has to be changed by hand for 0.6 |
| `:latest` | always the newest version; the file never has to be changed |
| `:0.5.7` | exactly this version |

### The backup server

From version 0.5.7 on it updates itself. When it sees a newer version on the main server, it downloads the same one from GitHub, checks it and starts
again, usually within a minute. If that version does not start, the previous one goes on copying. Its version, and the reason when an
update did not succeed, are in **Administration** on the main server.

- **An older backup server** has to be updated by hand once, in its own directory: `docker compose pull && docker compose up -d`.
- It needs access to github.com and a computer with an x86-64 processor. Otherwise update it by hand, after the main server.
- Only Broccolino is replaced, in `data/program`, not the rest of the image. Run the command above every few months to get the corrections of the system too.
- To update it only by hand, add `"--no-updates"` at the end of the line `command` in its `compose.yaml`.

### The computers

Within about an hour after the server is updated, the programs offer the same version to everyone. Choose “Update to version …” in the menu of its icon and click **Update**. It downloads, checks
and installs the new version and starts again.

Anything special about a particular version is in [Administration](administration.md#notes-on-versions).

---

[← 5. Add a backup server](5-backup.md) · [All steps](../README.md#get-started)
