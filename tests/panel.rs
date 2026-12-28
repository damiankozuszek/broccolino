use broccolino::client::{init, login, Client, Config};
use broccolino::server::{Keep, Server};
use broccolino::util::to_hex;
use serde_json::{json, Value};
use std::fs;
use std::io::Write;

mod common;
use common::Http;

#[test]
fn panel_guards_and_serves_files() {
    let d = tempfile::tempdir().unwrap();
    let s = Server::bind(&d.path().join("srv"), "127.0.0.1:0", Keep::default()).unwrap();
    let mut h = Http(s.web("127.0.0.1:0").unwrap(), String::new());
    let (server, key) = (s.addr().to_string(), s.key());
    std::thread::spawn(move || s.run());

    let root = d.path().join("a");
    fs::create_dir_all(root.join("ż folder")).unwrap();
    init(&root, &Config { server, remote: "Home".into(), device: "a".into(), key: key.into() }).unwrap();
    let mut a = Client::open(&root).unwrap();
    let big: Vec<u8> = (0..9_000_000u32).flat_map(|i| (i.wrapping_mul(2654435761) >> 13).to_le_bytes()).take(9_000_000).collect();
    fs::write(root.join("ż folder/big #1.bin"), &big).unwrap();
    fs::write(root.join("t"), "first").unwrap();
    a.sync().unwrap();
    fs::write(root.join("t"), "second version").unwrap();
    a.sync().unwrap();

    // Without signing in there is nothing but the page; the cookie alone is not enough for changes.
    assert_eq!(h.raw("GET", "/", "", "").0, 200);
    assert_eq!(h.raw("GET", "/theme.js", "", "").0, 200);
    let (code, head, font) = h.raw("GET", "/mono.woff2", "", "");
    assert!(code == 200 && font.starts_with(b"wOF2") && head.contains("max-age") && !head.contains("no-store"));
    // The document preview uses only libraries served by this server.
    for (p, kind) in [("pdf/pdf.mjs", "text/javascript"), ("pdf/pdf.worker.mjs", "text/javascript"), ("docx/docx-preview.js", "text/javascript"), ("docx/jszip.js", "text/javascript"), ("pdf/FoxitSans.pfb", ""), ("pdf/LiberationSans-Regular.ttf", "application/octet-stream")] {
        let (code, head, body) = h.raw("GET", &format!("/{p}"), "", "");
        if kind.is_empty() {
            assert_eq!(code, 401, "{p}");
            continue;
        }
        assert!(code == 200 && head.contains(kind) && head.to_lowercase().contains("content-encoding: gzip") && body.starts_with(&[0x1f, 0x8b]), "{p}: {head}");
    }
    for p in ["overview", "list", "trash", "recent", "versions?path=Home%2Ft", "download?path=Home%2Ft"] {
        assert_eq!(h.get(&format!("/api/{p}")).0, 401, "{p}");
    }
    for p in ["restore", "empty_trash", "delete"] {
        assert_eq!(h.post(&format!("/api/{p}"), json!({ "path": "Home/t" })).0, 401, "{p}");
    }
    let ja = "ja@example.com";
    let state = h.get("/api/state").1;
    assert!(state["setup"] == true && state["setup_key"] == true, "there are files already: {state}");
    assert_eq!(h.post("/api/login", json!({ "email": ja, "password": "" })).0, 403);
    assert_eq!(h.post("/api/setup", json!({ "key": "0".repeat(64), "email": ja, "password": "test password" })).0, 403);
    assert_eq!(h.post("/api/setup", json!({ "key": to_hex(&key), "email": ja, "password": "short" })).0, 400);
    assert_eq!(h.post("/api/setup", json!({ "key": to_hex(&key), "email": "ja", "password": "test password" })).0, 400);
    let (code, _, head) = h.post("/api/setup", json!({ "key": to_hex(&key), "email": ja, "password": "test password" }));
    assert!(code == 200 && head.contains("HttpOnly; SameSite=Strict"));
    let old = head.split("Set-Cookie: ").nth(1).unwrap().split(';').next().unwrap().to_string();
    assert_eq!(h.post("/api/login", json!({ "email": ja, "password": "test password!" })).0, 403);
    h.1 = old;
    assert_eq!(h.raw("POST", "/api/empty_trash", "", "{}").0, 403, "a request of a foreign page");

    let (_, o) = h.get("/api/list");
    assert_eq!((&o[0]["name"], &o[0]["files"], &o[0]["size"]), (&json!("Home"), &json!(2), &json!(9_000_014)));
    assert!(o[0]["time"].as_i64().unwrap() > 1_700_000_000);
    let (_, head, body) = h.raw("GET", "/api/download?path=Home%2F%C5%BC%20folder%2Fbig%20%231.bin", "", "");
    assert!(body == big && head.contains("application/octet-stream") && head.contains("Content-Length: 9000000"));
    let (_, v) = h.get("/api/versions?path=Home%2Ft");
    let first = v["items"][1]["rev"].as_u64().unwrap();
    assert_eq!(h.raw("GET", &format!("/api/download?path=Home%2Ft&rev={first}"), "", "").2, "first".as_bytes());
    let other = &h.get("/api/versions?path=Home%2F%C5%BC%20folder%2Fbig%20%231.bin").1["items"][0]["rev"];
    let foreign = format!("path=Home%2Ft&rev={other}");
    for p in ["path=..%2Fkey.txt", "path=", &foreign, "path=Home%2Ft&rev=9999"] {
        assert_eq!(h.get(&format!("/api/download?{p}")).0, 404, "{p}");
    }

    // Restoring in the panel reaches the device.
    assert_eq!(h.post("/api/restore", json!({ "path": "Home/t", "rev": first })).1["count"], 1);
    a.sync().unwrap();
    assert_eq!(fs::read_to_string(root.join("t")).unwrap(), "first");
    fs::remove_file(root.join("t")).unwrap();
    a.sync().unwrap();
    assert_eq!(h.get("/api/trash?path=Home").1["items"].as_array().unwrap().len(), 1);
    assert_eq!(h.post("/api/empty_trash", json!({ "path": "" })).1["count"], 1);

    // A folder deleted in the panel goes to the trash; the device connected with it stops with an error and loses nothing.
    assert_eq!(h.post("/api/delete", json!({ "path": "" })).0, 400);
    assert_eq!(h.post("/api/delete", json!({ "path": "Home" })).0, 200);
    assert_eq!(h.get("/api/list").1, json!([]));
    assert_eq!(h.get("/api/trash").1["items"].as_array().unwrap().len(), 1);
    fs::write(root.join("new"), "x").unwrap();
    assert!(a.sync().is_err());
    drop(a);
    let e = Client::open(&root).unwrap().sync().unwrap_err().to_string();
    assert!(e.contains("is no longer"), "{e}");
    assert!(root.join("ż folder/big #1.bin").exists());

    // A new password ends the earlier sign-ins.
    let stale = Http(h.0, h.1.clone());
    assert_eq!(h.post("/api/setup", json!({ "key": to_hex(&key), "password": "other test password" })).0, 200);
    assert_eq!(stale.get("/api/overview").0, 401);
}

/// A pretended mail server: gives the content of the message.
fn mailbox() -> (u16, std::sync::mpsc::Receiver<String>) {
    use std::io::{BufRead, BufReader};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut w = s.unwrap();
            let mut r = BufReader::new(w.try_clone().unwrap());
            w.write_all(b"220 test\r\n").unwrap();
            let (mut data, mut text, mut line) = (false, String::new(), String::new());
            while { line.clear(); r.read_line(&mut line).unwrap_or(0) > 0 } {
                let reply = match line.trim_end() {
                    "." if data => { data = false; tx.send(std::mem::take(&mut text)).unwrap(); "250 ok\r\n" }
                    _ if data => { text += &line; continue }
                    "DATA" => { data = true; "354 go on\r\n" }
                    "QUIT" => "221 pa\r\n",
                    _ => "250 ok\r\n",
                };
                if w.write_all(reply.as_bytes()).is_err() { break }
            }
        }
    });
    (port, rx)
}

/// The code from the link in the message (in quoted-printable, with broken lines) or from the answer.
fn code_in(mail: &str) -> String {
    let t = mail.replace("=\r\n", "");
    let body = t.split("\r\n\r\n").nth(1).unwrap().replace("\r\n", "");
    let text = if t.contains("base64") { String::from_utf8_lossy(&unbase64(&body)).into_owned() } else { t };
    text.split("/#/password/").nth(1).unwrap().chars().take_while(|c| c.is_ascii_hexdigit()).collect()
}
fn unbase64(s: &str) -> Vec<u8> {
    let abc = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bits: Vec<u32> = s.bytes().filter_map(|c| abc.iter().position(|x| *x == c)).map(|x| x as u32).collect();
    bits.chunks(4).flat_map(|c| { let n = c.iter().fold(0, |a, x| a << 6 | x) << (6 * (4 - c.len())); n.to_be_bytes()[1..c.len()].to_vec() }).collect()
}

#[test]
fn accounts_are_separate_and_limited() {
    let d = tempfile::tempdir().unwrap();
    let s = Server::bind(&d.path().join("srv"), "127.0.0.1:0", Keep::default()).unwrap();
    let web = s.web("127.0.0.1:0").unwrap();
    let (server, key) = (s.addr().to_string(), s.key());
    std::thread::spawn(move || s.run());
    let enter = |path: &str, body: Value| {
        let h = Http(web, String::new());
        let (code, _, head) = h.post(path, body);
        assert_eq!(code, 200, "{path} {head}");
        Http(web, head.split("Set-Cookie: ").nth(1).unwrap().split(';').next().unwrap().to_string())
    };
    let anyone = Http(web, String::new());
    let admin = enter("/api/setup", json!({ "key": to_hex(&key), "email": "Boss@example.com", "password": "the boss's word" }));
    // Without mail: the administrator gets a link to pass on.
    assert_eq!(anyone.post("/api/forgot", json!({ "email": "boss@example.com" })).0, 409);
    let add = |email: &str, quota: u64| {
        let (code, v, _) = admin.post("/api/admin/add_user", json!({ "email": email, "name": "Eve", "quota": quota }));
        assert_eq!((code, &v["sent"]), (200, &Value::Null), "{v}");
        v["code"].as_str().unwrap().to_string()
    };
    let code = add("eve@example.com", 1_000_000);
    assert_eq!(admin.post("/api/admin/add_user", json!({ "email": "EVE@example.com" })).0, 400);
    assert_eq!(anyone.post("/api/code", json!({ "code": code })).1["first"], true);
    assert_eq!(anyone.post("/api/use_code", json!({ "code": code, "password": "short" })).0, 400);
    let eve = enter("/api/use_code", json!({ "code": code, "password": "eve's word!!" }));
    assert_eq!(anyone.post("/api/use_code", json!({ "code": code, "password": "another word 1" })).0, 410);
    // An ordinary user does not administer.
    for p in ["users", "mail"] {
        assert_eq!((eve.get(&format!("/api/admin/{p}")).0, anyone.get(&format!("/api/admin/{p}")).0), (403, 401));
    }
    for p in ["add_user", "edit_user", "delete_user", "link", "mail"] {
        assert_eq!(eve.post(&format!("/api/admin/{p}"), json!({ "id": 1 })).0, 403, "{p}");
    }

    // Devices: the password is exchanged for a key.
    let folder = |n: &str, key| {
        let root = d.path().join(n);
        fs::create_dir_all(&root).unwrap();
        init(&root, &Config { server: server.clone(), remote: "/".into(), device: n.into(), key }).unwrap();
        (Client::open(&root).unwrap(), root)
    };
    assert!(login(&server, "eve@example.com", "the boss's word", "x").err().unwrap().to_string().contains("wrong"));
    assert!(login(&server, "nobody@example.com", "eve's word!!", "x").err().unwrap().to_string().contains("wrong"));
    let (mut a, ra) = folder("old-computer", key.into()); // the server key means the owner's files
    let (mut b, rb) = folder("boss-laptop", login(&server, "boss@example.com", "the boss's word", "boss-laptop").unwrap());
    let (mut o, ro) = folder("eve-laptop", login(&server, " Eve@example.com", "eve's word!!", "eve-laptop").unwrap());
    let same = vec![7u8; 700_000];
    fs::write(ra.join("secret.bin"), &same).unwrap();
    a.sync().unwrap();
    b.sync().unwrap();
    assert_eq!(fs::read(rb.join("secret.bin")).unwrap(), same);
    o.sync().unwrap();
    assert!(!ro.join("secret.bin").exists());
    // The same file in another account: the server does not reveal that it already knows it.
    fs::write(ro.join("mine.bin"), &same).unwrap();
    let st = o.sync().unwrap();
    assert!(st.uploaded_files == 1 && st.bytes_up > 0, "{st:?}");
    assert_eq!(eve.get("/api/list").1[0]["name"], "mine.bin");
    assert_eq!(admin.get("/api/list").1[0]["name"], "secret.bin");
    assert_eq!((eve.get("/api/download?path=secret.bin").0, eve.get("/api/versions?path=secret.bin").1["items"].as_array().unwrap().len()), (404, 0));

    // The limit: the file does not fit, but the other changes go through, and deletions always do.
    let big: Vec<u8> = (0..500_000u32).map(|i| (i.wrapping_mul(2654435761) >> 11) as u8).collect();
    fs::write(ro.join("big.bin"), &big).unwrap();
    fs::write(ro.join("note"), "x").unwrap();
    let st = o.sync().unwrap();
    assert_eq!((st.uploaded_files, st.over_quota, o.pending()), (1, 1, vec!["big.bin"]));
    let huge = fs::File::create(ro.join("huge.bin")).unwrap();
    huge.set_len(20_000_000).unwrap();
    drop(huge);
    let st = o.sync().unwrap();
    assert_eq!((st.over_quota, st.bytes_up), (2, 0), "without trying to send");
    fs::remove_file(ro.join("huge.bin")).unwrap();
    fs::remove_file(ro.join("mine.bin")).unwrap();
    assert_eq!(o.sync().unwrap().deleted_remote, 1);
    let me = eve.get("/api/me").1;
    assert_eq!((&me["used"], &me["limit"]), (&json!(700_001), &json!(1_000_000)), "the trash takes up space");
    eve.post("/api/empty_trash", json!({ "path": "" }));
    assert_eq!(o.sync().unwrap().uploaded_files, 1);
    assert!(o.pending().is_empty());

    // The rank and the limit change at once; nobody else can touch the server owner.
    let users = admin.get("/api/admin/users").1["users"].clone();
    let id = |mail: &str| users.as_array().unwrap().iter().find(|u| u["email"] == mail).unwrap()["id"].clone();
    let edit = |h: &Http, mail: &str, extra: Value| {
        let mut v = json!({ "id": id(mail), "email": mail, "name": "Eve", "quota": 1000 });
        v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        h.post("/api/admin/edit_user", v).0
    };
    assert_eq!(edit(&admin, "eve@example.com", json!({ "admin": true })), 200);
    assert_eq!((eve.get("/api/admin/users").0, &eve.get("/api/me").1["limit"]), (200, &Value::Null));
    assert_eq!(edit(&eve, "boss@example.com", json!({ "admin": false })), 403);
    assert_eq!(eve.post("/api/admin/link", json!({ "id": id("boss@example.com") })).0, 403);
    assert_eq!(eve.post("/api/admin/delete_user", json!({ "id": id("boss@example.com") })).0, 403);
    assert_eq!(edit(&admin, "boss@example.com", json!({ "admin": false })), 400);
    assert_eq!(edit(&admin, "eve@example.com", json!({})), 200);
    assert_eq!(eve.get("/api/admin/users").0, 403);

    // Blocking: the panel and the device lose access at once, and the files on the computer stay.
    assert_eq!(edit(&admin, "eve@example.com", json!({ "blocked": true })), 200);
    assert_eq!(eve.get("/api/me").0, 401);
    assert!(login(&server, "eve@example.com", "eve's word!!", "x").is_err());
    let err = (0..3).find_map(|_| o.sync().err().map(|e| format!("{e:#}")).filter(|e| e.contains("no longer knows"))).unwrap();
    assert!(err.contains("no longer knows") && ro.join("big.bin").exists());
    assert_eq!(edit(&admin, "eve@example.com", json!({})), 200);
    o.sync().unwrap();
    assert_eq!(eve.get("/api/me").0, 200);

    // Mail: first a test, then invitations and password recovery.
    let (port, mails) = mailbox();
    let mail = json!({ "host": "127.0.0.1", "port": port, "security": "none", "from": "broc@example.com", "address": "http://panel:7421/" });
    let mut wrong = mail.clone();
    wrong["port"] = json!(1);
    assert_eq!(admin.post("/api/admin/mail", wrong).0, 400);
    assert_eq!(admin.get("/api/admin/mail").1, Value::Null);
    assert_eq!(admin.post("/api/admin/mail", mail).0, 200);
    let wait = || mails.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
    assert!(wait().contains("boss@example.com"));
    assert_eq!(anyone.post("/api/forgot", json!({ "email": "nobody@example.com" })).0, 200, "does not reveal that there is no account");
    assert_eq!(anyone.post("/api/forgot", json!({ "email": "EVE@example.com" })).0, 200);
    let m = wait();
    assert!(m.contains("To: eve@example.com"), "{m}");
    let fresh = enter("/api/use_code", json!({ "code": code_in(&m), "password": "eve's new word" }));
    assert_eq!((fresh.get("/api/me").0, eve.get("/api/me").0), (200, 401), "the old sign-ins have ended");
    assert_eq!(anyone.post("/api/login", json!({ "email": "eve@example.com", "password": "eve's word!!" })).0, 403);
    o.sync().unwrap(); // the device has a key of its own
    assert_eq!(fresh.post("/api/password", json!({ "old": "not this", "password": "yet another" })).0, 403);

    // Disconnecting a device and deleting an account.
    let dev = fresh.get("/api/me").1["devices"][0]["id"].clone();
    assert_eq!(admin.post("/api/remove_device", json!({ "id": dev })).0, 404, "a device of another person");
    assert_eq!(fresh.post("/api/remove_device", json!({ "id": dev })).0, 200);
    assert!(o.sync().is_err() && o.sync().is_err());
    drop(o);
    let spaces = || fs::read_dir(d.path().join("srv/spaces")).unwrap().count();
    assert_eq!(spaces(), 1);
    assert_eq!(admin.post("/api/admin/delete_user", json!({ "id": id("eve@example.com") })).0, 200);
    assert_eq!((spaces(), fresh.get("/api/me").0), (0, 401));
    b.sync().unwrap();
    a.sync().unwrap();

    // Guessing the password: after ten attempts even the right one is refused.
    std::thread::scope(|s| (0..5).for_each(|_| drop(s.spawn(|| (0..2).for_each(|_| drop(anyone.post("/api/login", json!({ "email": "boss@example.com", "password": "guessing" }))))))));
    assert_eq!(anyone.post("/api/login", json!({ "email": "boss@example.com", "password": "the boss's word" })).0, 429);
    // The server key recovers the owner's account.
    enter("/api/setup", json!({ "key": to_hex(&key), "password": "a recovered word" }));
}

/// The first account of a new server needs no key, but only in its own network and only when nothing is there yet.
#[test]
fn first_account_without_the_key() {
    let d = tempfile::tempdir().unwrap();
    let s = Server::bind(d.path(), "127.0.0.1:0", Keep::default()).unwrap();
    let h = Http(s.web("127.0.0.1:0").unwrap(), String::new());
    std::thread::spawn(move || s.run());
    let new = |mail: &str| json!({ "email": mail, "password": "test password" }).to_string();
    let ask = |extra: &str, mail: &str| h.raw("POST", "/api/setup", &format!("X-Broccolino: 1\r\n{extra}"), &new(mail)).0;
    assert_eq!(h.get("/api/state").1["setup_key"], false);
    // Through a proxy from the internet, or with a proxy that says something unknown.
    for from in ["X-Forwarded-For: 203.0.113.5\r\n", "X-Forwarded-For: 192.168.1.5, 203.0.113.5\r\n", "CF-Connecting-IP: 203.0.113.5\r\n", "Forwarded: for=unknown\r\n"] {
        assert_eq!(ask(from, "thief@example.com"), 403, "{from}");
    }
    assert_eq!(ask("X-Forwarded-For: 192.168.1.5\r\n", "ada@example.com"), 200);
    // There is an owner now: nobody becomes one again, and the password cannot be changed this way.
    let state = h.get("/api/state").1;
    assert!(state["setup"] == false && state["setup_key"] == true, "{state}");
    assert_eq!(ask("", "thief@example.com"), 403);
    assert_eq!(h.post("/api/login", json!({ "email": "ada@example.com", "password": "test password" })).0, 200);
}

/// Two pictures of one pixel.
const DOT: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
const DOT2: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

#[test]
fn own_look_and_pictures() {
    let d = tempfile::tempdir().unwrap();
    let s = Server::bind(&d.path().join("srv"), "127.0.0.1:0", Keep::default()).unwrap();
    let web = s.web("127.0.0.1:0").unwrap();
    let (server, key) = (s.addr().to_string(), s.key());
    std::thread::spawn(move || s.run());
    let enter = |path: &str, body: Value| {
        let (code, _, head) = Http(web, String::new()).post(path, body);
        assert_eq!(code, 200, "{path} {head}");
        Http(web, head.split("Set-Cookie: ").nth(1).unwrap().split(';').next().unwrap().to_string())
    };
    let anyone = Http(web, String::new());
    let admin = enter("/api/setup", json!({ "key": to_hex(&key), "email": "boss@example.com", "password": "the boss's word" }));
    let code = admin.post("/api/admin/add_user", json!({ "email": "eve@example.com", "name": "Eve" })).1["code"].take();
    let eve = enter("/api/use_code", json!({ "code": code, "password": "eve's word!!" }));
    let text = |path: &str| {
        let (code, head, body) = anyone.raw("GET", path, "", "");
        assert_eq!(code, 200, "{path}");
        (head, String::from_utf8(body).unwrap())
    };
    let brand = || {
        let js = text("/lang.js").1;
        serde_json::from_str::<Value>(js.split("const BRAND = ").nth(1).unwrap().split(";\n").next().unwrap()).unwrap()
    };

    // At the start everything looks as usual.
    assert!(text("/").1.contains("<title>Broccolino</title>") && text("/").1.contains("href=\"/icon.svg\"") && text("/brand.css").1.is_empty());
    assert_eq!((&brand()["name"], &brand()["logo"]), (&json!(""), &Value::Null));
    // A trial of colours changes nothing yet.
    assert!(text("/brand.css?main=%23c8324a&tint=%23808080").1.contains("--fill:#c8324a") && text("/brand.css").1.is_empty());

    let new = json!({ "name": " Blue & <Sons> ", "main": "#2f6fde", "tint": "#808080", "theme": "light", "logo": DOT, "icon": DOT });
    assert_eq!((anyone.post("/api/admin/brand", new.clone()).0, eve.post("/api/admin/brand", new.clone()).0), (401, 403));
    assert_eq!(admin.post("/api/admin/brand", new.clone()).0, 200);
    let b = brand();
    let logo = b["logo"].as_str().unwrap().to_string();
    assert_eq!((&b["name"], &b["theme"], &b["logo_dark"]), (&json!("Blue & <Sons>"), &json!("light"), &Value::Null));
    let (head, page) = text("/");
    assert!(page.contains("<title>Blue &amp; &lt;Sons>") && page.contains(&format!("href=\"/pic/{logo}\"")) && head.contains("text/html"));
    assert!(text("/brand.css").1.contains(":root[data-theme=dark]{--bg:#"));
    // The logo is on the sign-in page, so everybody may see it.
    let (code, head, data) = anyone.raw("GET", &format!("/pic/{logo}"), "", "");
    assert!(code == 200 && head.contains("image/png") && head.contains("immutable") && !head.contains("no-store") && data == unbase64(DOT), "{head}");

    // What is not mentioned stays, and nothing changes when something is wrong.
    for wrong in [json!({ "logo": "bm90IGEgcGljdHVyZQ==" }), json!({ "logo": "?" }), json!({ "main": "red", "tint": "#808080" }), json!({ "main": "#2f6fde" }), json!({ "theme": "pink" })] {
        assert_eq!(admin.post("/api/admin/brand", wrong.clone()).0, 400, "{wrong}");
    }
    assert_eq!(brand(), b);
    assert_eq!(admin.post("/api/admin/brand", json!({ "name": "Blue", "icon": null })).0, 200);
    assert_eq!((&brand()["name"], &brand()["logo"], &brand()["icon"], &brand()["main"]), (&json!("Blue"), &json!(logo), &Value::Null, &json!("")));

    // Messages are signed with the same name.
    let (port, mails) = mailbox();
    let mail = json!({ "host": "127.0.0.1", "port": port, "security": "none", "from": "a@example.com", "address": "https://files.example.com" });
    assert_eq!(admin.post("/api/admin/mail", mail).0, 200);
    mails.recv().unwrap();
    admin.post("/api/admin/add_user", json!({ "email": "z@example.com", "name": "Zed" }));
    let m = mails.recv().unwrap();
    assert!(m.contains("Subject: Your Blue account") && !m.contains("Broccolino"), "{m}");

    // People: a drawing from the start, another one, an own picture.
    let id = |h: &Http| h.get("/api/state").1["user"]["avatar"].as_str().unwrap().to_string();
    let first = id(&eve);
    assert_eq!(first.len(), 24);
    assert_eq!(anyone.post("/api/avatar", json!({ "picture": DOT2 })).0, 401);
    assert_eq!(eve.post("/api/avatar", json!({ "seed": "0123" })).0, 400);
    assert_eq!(eve.post("/api/avatar", json!({ "seed": "00112233445566778899aabb" })).1["avatar"], "00112233445566778899aabb");
    assert_eq!(eve.post("/api/avatar", json!({ "picture": "bm90IGEgcGljdHVyZQ==" })).0, 400);
    assert_eq!(eve.post("/api/avatar", json!({ "picture": DOT2 })).0, 200);
    let own = id(&eve);
    assert!(own.starts_with("img-") && admin.get("/api/people?q=eve").1[0]["avatar"] == own);
    assert_eq!((admin.raw("GET", &format!("/pic/{own}"), "", "").2, anyone.raw("GET", &format!("/pic/{own}"), "", "").0), (unbase64(DOT2), 404));

    // The program on a computer gets the same.
    let root = d.path().join("a");
    fs::create_dir_all(&root).unwrap();
    init(&root, &Config { server: server.clone(), remote: "/".into(), device: "a".into(), key: login(&server, "eve@example.com", "eve's word!!", "a").unwrap() }).unwrap();
    let mut r = broccolino::client::remote::Remote::open(&root).unwrap();
    assert_eq!((r.account().unwrap().avatar, r.look().unwrap()), (own.clone(), ("Blue".into(), None, Some(logo))));
    assert_eq!(r.picture(&own).unwrap(), unbase64(DOT2));
    assert!(r.picture("img-none").is_err());

    assert_eq!(eve.post("/api/avatar", json!({})).1["avatar"], first);
    assert_eq!(admin.post("/api/admin/brand", json!({ "logo": null, "logo_dark": null, "icon": null })).0, 200);
    assert!(text("/").1.contains("<title>Broccolino</title>") && text("/").1.contains("/icon.svg") && text("/brand.css").1.is_empty());
}
