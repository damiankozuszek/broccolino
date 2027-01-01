# 6. Keep it up to date

The order is: the main server, the backup server, then the computers. You do not have to watch over it: the program on a computer takes
only the version that its server already has. A newer server works with older programs.

### How you find out

When there is a new version of the server, the program on an **administrator's** computer tells about it. Click its icon, choose “New version of the server” and then “What is new”:
the page says what is new. The version that the server has now is at the bottom of the menu under your picture in the web panel. The list of all changes is [here](../CHANGELOG.md).

### The servers

In the directory with `compose.yaml`, first on the main server and then on the backup server:

```bash
docker compose pull && docker compose up -d
```

It takes a few seconds, and the files stay where they are. People have to sign in to the panel again.

The line `image` in `compose.yaml` decides which versions you get:

| Ending | Meaning |
|---|---|
| `:0.5` | all fixes of version 0.5; the number has to be changed by hand for 0.6 |
| `:latest` | always the newest version; the file never has to be changed |
| `:0.5.6` | exactly this version |

### The computers

Within about an hour after the server is updated, the programs offer the same version to everyone. Choose “Update to version …” in the menu of its icon and click **Update**. It downloads, checks
and installs the new version and starts again.

Anything special about a particular version is in [Administration](administration.md#notes-on-versions).

---

[← 5. Add a backup server](5-backup.md) · [All steps](../README.md#get-started)
