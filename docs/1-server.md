# 1. Install the server

**You need:** a computer that stays turned on, with Linux and [Docker](https://docs.docker.com/engine/install/). A small home server, an old
laptop or a rented virtual server is enough. All commands below are typed on that computer, directly or over SSH.

### Check Docker

```bash
docker compose version
```

If a version number appears, go on. If the command is not found, install Docker as [its page](https://docs.docker.com/engine/install/)
says for your system. If you see `permission denied`, write `sudo` before every `docker` command.

### Start the server

Copy and paste these lines. They make a directory, download one configuration file and start Broccolino:

```bash
mkdir broccolino && cd broccolino
curl -fsSLO https://raw.githubusercontent.com/damiankozuszek/broccolino/main/compose.yaml
docker compose up -d
```

Your files and accounts will be in the `data` directory next to `compose.yaml`.

### Create your account

1. Find the address of the server: `hostname -I` prints it first, for example `192.168.1.10`.
2. On any computer in the same network open `http://192.168.1.10:7421` in the browser, with your address.
3. Enter an e-mail and a password. This first account is the **owner** and administrator of the server.

<img src="img/first-account.png" width="700" alt="The page where the first account is created">

> [!IMPORTANT]
> Do it right after the start: the first person who opens the panel of a new server becomes its owner.

> [!WARNING]
> On a rented server, or any other outside your network, do [step 2](2-internet.md) first and create the account at the `https://` address. The panel then
> also asks for the [server key](#save-the-server-key).

That is all. You can already drop files onto the page.

### Save the server key

The server made a key for itself. It recovers the owner's account when the password is lost, and connects a backup server.
Show it and keep it in a safe place, such as a password manager:

```bash
docker compose exec broccolino cat /data/key.txt
```

### When something does not work

| What you see | What to do |
|---|---|
| The page does not open | Run `docker compose ps`. If the state is not `Up`, `docker compose logs` says why. |
| It is `Up`, but the page still does not open | A firewall may block port 7421, or the computers are in different networks. |
| `port is already allocated` | Another program uses the port. Change the **first** number in `ports` in `compose.yaml`, e.g. `"8421:7421"`, and use it in the address. |
| The panel asks for the server key | You are connecting from outside the network of the server, or there are already files on it. Paste the key shown by the command above. |

Other settings, such as another place for the data: [Administration](administration.md#settings-of-the-server).

---

[All steps](../README.md#get-started) · [2. Reach it from anywhere →](2-internet.md)
