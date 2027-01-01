# 5. Add a backup server

A second computer can keep a copy of the whole server: files, accounts, shares, the look, the trash and previous versions. Every change gets there within about a
second. When the main server breaks down, the copy takes its place.

**You need:** another computer with Linux and Docker, with as much disk space as the main server uses. It needs no desktop and no
open ports. It only has to reach the address of the main server, so it can also stand in another building.

### Start the copy

**1.** On the **main** server show its key and copy it:

```bash
docker compose exec broccolino cat /data/key.txt
```

**2.** On the **second** computer make a directory, download the configuration of a backup server and open a file for the key:

```bash
mkdir -p broccolino/data && cd broccolino
curl -fsSL -o compose.yaml https://raw.githubusercontent.com/damiankozuszek/broccolino/main/compose.backup.yaml
nano data/key.txt
```

Paste the key, save with Ctrl+O and Enter, and leave with Ctrl+X.

**3.** Open `compose.yaml` with `nano compose.yaml` and put the address of **your** main server in this line. An address like `https://files.example.com` works too:

```yaml
    command: ["--copy-of", "192.168.1.10:7420"]
```

**4.** Start it and watch:

```bash
docker compose up -d
docker compose logs -f
```

When you see `the copy of … is up to date`, it is ready. Ctrl+C ends watching, and the copy goes on working.

### Check it

The page **Administration** on the main server shows the state of the copy. If [mail](3-setup.md#mail) is set up, the owner gets a message
when there has been no complete copy for over a day.

Later you update only the main server; the copy [takes its version by itself](6-updates.md#the-backup-server).

> [!NOTE]
> A live copy repeats deletions too. Files deleted or overwritten by mistake are in the trash and in previous versions for 30 days, on both servers.

### When the main server is lost

1. **Make sure that the old server does not start again.** Two servers at once would accept different changes.
2. On the second computer replace the configuration with the ordinary one. The `data` directory stays:

   ```bash
   docker compose down
   curl -fsSL -o compose.yaml https://raw.githubusercontent.com/damiankozuszek/broccolino/main/compose.yaml
   docker compose pull
   docker compose up -d
   ```

3. Give this computer the address of the old server: change the domain or the proxy, or give it the same IP address. The programs on
   computers connect by themselves and send again what had not got to the copy in time. If the address has to be different,
   disconnect the computers in the program and connect them again.

**Going back** to a repaired main computer: make it a backup server of this one with an empty `data` directory, wait until the copy is up to date, and
change their places in the same way.

### Without Docker

On any Linux: take `broc-server` from `broccolino-linux-x86_64.tar.gz` in the [releases](https://github.com/damiankozuszek/broccolino/releases/latest), put the key in
`/srv/broccolino/key.txt`, and this in `/etc/systemd/system/broccolino-backup.service`:

```ini
[Service]
ExecStart=/usr/local/bin/broc-server --data /srv/broccolino --listen 127.0.0.1:7420 --copy-of 192.168.1.10:7420
Restart=always
RestartSec=5

[Install]
WantedBy=multi-user.target
```

Turn it on with `systemctl enable --now broccolino-backup`. It [updates itself](6-updates.md#the-backup-server) like the one in Docker. To make it the main server, put the newest `broc-server` in place, remove `--copy-of …`, listen on `0.0.0.0:7420` and restart the
service.

---

[← 4. Install the program on computers](4-computers.md) · [All steps](../README.md#get-started) · [6. Keep it up to date →](6-updates.md)
