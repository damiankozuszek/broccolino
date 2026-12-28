# 6. Keep it up to date

Update in this order: the main server, the backup server, then the computers. A newer server works with older programs.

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
| `:0.5.3` | exactly this version |

### The computers

The program looks for a new version by itself and tells about it. Choose “Update to version …” in the menu of its icon and click **Update**. It downloads, checks
and installs the new version and starts again.

Anything special about a particular version is in [Administration](administration.md#notes-on-versions).

---

[← 5. Add a backup server](5-backup.md) · [All steps](../README.md#get-started)
