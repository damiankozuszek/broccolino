# 2. Reach it from anywhere

**You can skip this step** if the files are needed only at home or in the office. Everything works in one network without it.

The panel does not encrypt traffic by itself, so do not open port 7421 to the internet. Put a **proxy with HTTPS** in front of
it. The easiest one to use is [Nginx Proxy Manager](https://nginxproxymanager.com/guide/), which has its own web page and gets the certificate for you.

**You need:** a domain, e.g. `files.example.com`, that points to the public address of your network, and ports 80 and 443
forwarded in the router to the computer with the proxy.

### Settings in Nginx Proxy Manager

Choose **Hosts → Proxy Hosts → Add Proxy Host** and fill in:

| Field | Value |
|---|---|
| Domain Names | `files.example.com` |
| Scheme | `http` |
| Forward Hostname / IP | the address of the server, e.g. `192.168.1.10` |
| Forward Port | `7421` |
| Websockets Support | **on** – the program on computers needs it |

On the **SSL** tab choose **Request a new SSL Certificate** and turn on **Force SSL**.

### Check it

Open `https://files.example.com` on a phone with Wi-Fi turned off. The sign-in page should appear. From now on give people this address,
for the browser and for the program. Port 7420 does not have to be open.

At home the local address, e.g. `192.168.1.10`, is faster, because it bypasses the proxy.

### Another proxy

Your own nginx configuration needs `proxy_http_version 1.1`, the `Upgrade` and `Connection` headers and `X-Forwarded-Proto`. The
browser sends files in parts of 4 MB, so `client_max_body_size` has to be at least `5m`. For a [network drive](using.md#network-drive-webdav) it has to be
larger than the largest file. In the program, the variable `SSL_CERT_FILE` points to your own certificate authority.

---

[← 1. Install the server](1-server.md) · [All steps](../README.md#get-started) · [3. Set it up and add people →](3-setup.md)
