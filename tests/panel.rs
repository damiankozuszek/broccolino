use broccolino::client::{init, login, Client, Config};
use broccolino::server::{Keep, Server};
use broccolino::util::to_hex;
use serde_json::{json, Value};
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};

struct Http(SocketAddr, String);

impl Http {
    /// Zwraca kod, nagłówki i treść.
    fn raw(&self, method: &str, path: &str, extra: &str, body: &str) -> (u16, String, Vec<u8>) {
        let mut s = TcpStream::connect(self.0).unwrap();
        let cookie = &self.1;
        write!(s, "{method} {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\nCookie: {cookie}\r\n{extra}Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        let mut b = Vec::new();
        s.read_to_end(&mut b).unwrap();
        let end = b.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8(b[..end].to_vec()).unwrap();
        (head[9..12].parse().unwrap(), head, b[end + 4..].to_vec())
    }
    fn get(&self, path: &str) -> (u16, Value) {
        let (code, _, b) = self.raw("GET", path, "", "");
        (code, serde_json::from_slice(&b).unwrap_or_default())
    }
    fn post(&self, path: &str, body: Value) -> (u16, Value, String) {
        let (code, head, b) = self.raw("POST", path, "X-Broccolino: 1\r\n", &body.to_string());
        (code, serde_json::from_slice(&b).unwrap_or_default(), head)
    }
}

#[test]
fn panel_guards_and_serves_files() {
    let d = tempfile::tempdir().unwrap();
    let s = Server::bind(&d.path().join("srv"), "127.0.0.1:0", Keep::default()).unwrap();
    let mut h = Http(s.web("127.0.0.1:0").unwrap(), String::new());
    let (server, key) = (s.addr().to_string(), s.key());
    std::thread::spawn(move || s.run());

    let root = d.path().join("a");
    fs::create_dir_all(root.join("żółty folder")).unwrap();
    init(&root, &Config { server, remote: "Dom".into(), device: "a".into(), key: key.into() }).unwrap();
    let mut a = Client::open(&root).unwrap();
    let big: Vec<u8> = (0..9_000_000u32).flat_map(|i| (i.wrapping_mul(2654435761) >> 13).to_le_bytes()).take(9_000_000).collect();
    fs::write(root.join("żółty folder/duży #1.bin"), &big).unwrap();
    fs::write(root.join("t"), "pierwsza").unwrap();
    a.sync().unwrap();
    fs::write(root.join("t"), "druga wersja").unwrap();
    a.sync().unwrap();

    // Bez logowania nic poza stroną; samo ciasteczko nie wystarczy do zmian.
    assert_eq!(h.raw("GET", "/", "", "").0, 200);
    assert_eq!(h.raw("GET", "/theme.js", "", "").0, 200);
    let (code, head, font) = h.raw("GET", "/mono.woff2", "", "");
    assert!(code == 200 && font.starts_with(b"wOF2") && head.contains("max-age") && !head.contains("no-store"));
    for p in ["overview", "list", "trash", "recent", "versions?path=Dom%2Ft", "download?path=Dom%2Ft"] {
        assert_eq!(h.get(&format!("/api/{p}")).0, 401, "{p}");
    }
    for p in ["restore", "empty_trash", "delete"] {
        assert_eq!(h.post(&format!("/api/{p}"), json!({ "path": "Dom/t" })).0, 401, "{p}");
    }
    let ja = "ja@dom.pl";
    assert_eq!(h.get("/api/state").1["setup"], true);
    assert_eq!(h.post("/api/login", json!({ "email": ja, "password": "" })).0, 403);
    assert_eq!(h.post("/api/setup", json!({ "key": "0".repeat(64), "email": ja, "password": "testowe hasło" })).0, 403);
    assert_eq!(h.post("/api/setup", json!({ "key": to_hex(&key), "email": ja, "password": "krótkie" })).0, 400);
    assert_eq!(h.post("/api/setup", json!({ "key": to_hex(&key), "email": "ja", "password": "testowe hasło" })).0, 400);
    let (code, _, head) = h.post("/api/setup", json!({ "key": to_hex(&key), "email": ja, "password": "testowe hasło" }));
    assert!(code == 200 && head.contains("HttpOnly; SameSite=Strict"));
    let old = head.split("Set-Cookie: ").nth(1).unwrap().split(';').next().unwrap().to_string();
    assert_eq!(h.post("/api/login", json!({ "email": ja, "password": "testowe hasło!" })).0, 403);
    h.1 = old;
    assert_eq!(h.raw("POST", "/api/empty_trash", "", "{}").0, 403, "żądanie obcej strony");

    let (_, o) = h.get("/api/overview");
    assert_eq!((&o["folders"][0]["name"], &o["folders"][0]["files"]), (&json!("Dom"), &json!(2)));
    let (_, head, body) = h.raw("GET", "/api/download?path=Dom%2F%C5%BC%C3%B3%C5%82ty%20folder%2Fdu%C5%BCy%20%231.bin", "", "");
    assert!(body == big && head.contains("application/octet-stream") && head.contains("Content-Length: 9000000"));
    let (_, v) = h.get("/api/versions?path=Dom%2Ft");
    let first = v["items"][1]["rev"].as_u64().unwrap();
    assert_eq!(h.raw("GET", &format!("/api/download?path=Dom%2Ft&rev={first}"), "", "").2, "pierwsza".as_bytes());
    let other = &h.get("/api/versions?path=Dom%2F%C5%BC%C3%B3%C5%82ty%20folder%2Fdu%C5%BCy%20%231.bin").1["items"][0]["rev"];
    let foreign = format!("path=Dom%2Ft&rev={other}");
    for p in ["path=..%2Fkey.txt", "path=", "path=Dom%2F%C5%BC%C3%B3%C5%82ty%20folder", &foreign, "path=Dom%2Ft&rev=9999"] {
        assert_eq!(h.get(&format!("/api/download?{p}")).0, 404, "{p}");
    }

    // Przywrócenie z panelu trafia na urządzenie.
    assert_eq!(h.post("/api/restore", json!({ "path": "Dom/t", "rev": first })).1["count"], 1);
    a.sync().unwrap();
    assert_eq!(fs::read_to_string(root.join("t")).unwrap(), "pierwsza");
    fs::remove_file(root.join("t")).unwrap();
    a.sync().unwrap();
    assert_eq!(h.get("/api/trash?path=Dom").1["items"].as_array().unwrap().len(), 1);
    assert_eq!(h.post("/api/empty_trash", json!({ "path": "" })).1["count"], 1);

    // Folder usunięty w panelu trafia do kosza; połączone z nim urządzenie staje z błędem i nic nie traci.
    assert_eq!(h.post("/api/delete", json!({ "path": "" })).0, 400);
    assert_eq!(h.post("/api/delete", json!({ "path": "Dom" })).0, 200);
    assert_eq!(h.get("/api/list").1, json!([]));
    assert_eq!(h.get("/api/trash").1["items"].as_array().unwrap().len(), 1);
    fs::write(root.join("nowy"), "x").unwrap();
    assert!(a.sync().is_err());
    drop(a);
    let e = Client::open(&root).unwrap().sync().unwrap_err().to_string();
    assert!(e.contains("nie ma już folderu"), "{e}");
    assert!(root.join("żółty folder/duży #1.bin").exists());

    // Nowe hasło unieważnia dawne logowania.
    let stale = Http(h.0, h.1.clone());
    assert_eq!(h.post("/api/setup", json!({ "key": to_hex(&key), "password": "inne testowe hasło" })).0, 200);
    assert_eq!(stale.get("/api/overview").0, 401);
}

/// Udawany serwer poczty: oddaje treść wiadomości.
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
                    "DATA" => { data = true; "354 dalej\r\n" }
                    "QUIT" => "221 pa\r\n",
                    _ => "250 ok\r\n",
                };
                if w.write_all(reply.as_bytes()).is_err() { break }
            }
        }
    });
    (port, rx)
}

/// Kod z linku w wiadomości (treść jest w quoted-printable, z łamaniem wierszy) albo z odpowiedzi.
fn code_in(mail: &str) -> String {
    let t = mail.replace("=\r\n", "");
    let body = t.split("\r\n\r\n").nth(1).unwrap().replace("\r\n", "");
    let text = if t.contains("base64") { String::from_utf8_lossy(&unbase64(&body)).into_owned() } else { t };
    text.split("/#/haslo/").nth(1).unwrap().chars().take_while(|c| c.is_ascii_hexdigit()).collect()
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
    let admin = enter("/api/setup", json!({ "key": to_hex(&key), "email": "Szef@dom.pl", "password": "hasło szefa" }));
    // Bez poczty: administrator dostaje link do przekazania.
    assert_eq!(anyone.post("/api/forgot", json!({ "email": "szef@dom.pl" })).0, 409);
    let add = |email: &str, quota: u64| {
        let (code, v, _) = admin.post("/api/admin/add_user", json!({ "email": email, "name": "Ola", "quota": quota }));
        assert_eq!((code, &v["sent"]), (200, &Value::Null), "{v}");
        v["code"].as_str().unwrap().to_string()
    };
    let code = add("ola@dom.pl", 1_000_000);
    assert_eq!(admin.post("/api/admin/add_user", json!({ "email": "OLA@dom.pl" })).0, 400);
    assert_eq!(anyone.post("/api/code", json!({ "code": code })).1["first"], true);
    assert_eq!(anyone.post("/api/use_code", json!({ "code": code, "password": "krótkie" })).0, 400);
    let ola = enter("/api/use_code", json!({ "code": code, "password": "hasło oli!" }));
    assert_eq!(anyone.post("/api/use_code", json!({ "code": code, "password": "inne hasło 1" })).0, 410);
    // Zwykły użytkownik nie administruje.
    for p in ["users", "mail"] {
        assert_eq!((ola.get(&format!("/api/admin/{p}")).0, anyone.get(&format!("/api/admin/{p}")).0), (403, 401));
    }
    for p in ["add_user", "edit_user", "delete_user", "link", "mail"] {
        assert_eq!(ola.post(&format!("/api/admin/{p}"), json!({ "id": 1 })).0, 403, "{p}");
    }

    // Urządzenia: hasło wymienia się na klucz.
    let folder = |n: &str, key| {
        let root = d.path().join(n);
        fs::create_dir_all(&root).unwrap();
        init(&root, &Config { server: server.clone(), remote: "/".into(), device: n.into(), key }).unwrap();
        (Client::open(&root).unwrap(), root)
    };
    assert!(login(&server, "ola@dom.pl", "hasło szefa", "x").err().unwrap().to_string().contains("nieprawidłowy"));
    assert!(login(&server, "nikt@dom.pl", "hasło oli!", "x").err().unwrap().to_string().contains("nieprawidłowy"));
    let (mut a, ra) = folder("stary-komputer", key.into()); // klucz serwera to pliki właściciela
    let (mut b, rb) = folder("szef-laptop", login(&server, "szef@dom.pl", "hasło szefa", "szef-laptop").unwrap());
    let (mut o, ro) = folder("ola-laptop", login(&server, " Ola@dom.pl", "hasło oli!", "ola-laptop").unwrap());
    let same = vec![7u8; 700_000];
    fs::write(ra.join("tajne.bin"), &same).unwrap();
    a.sync().unwrap();
    b.sync().unwrap();
    assert_eq!(fs::read(rb.join("tajne.bin")).unwrap(), same);
    o.sync().unwrap();
    assert!(!ro.join("tajne.bin").exists());
    // Ten sam plik na innym koncie: serwer nie zdradza, że już go zna.
    fs::write(ro.join("moje.bin"), &same).unwrap();
    let st = o.sync().unwrap();
    assert!(st.uploaded_files == 1 && st.bytes_up > 0, "{st:?}");
    assert_eq!(ola.get("/api/list").1[0]["name"], "moje.bin");
    assert_eq!(admin.get("/api/list").1[0]["name"], "tajne.bin");
    assert_eq!((ola.get("/api/download?path=tajne.bin").0, ola.get("/api/versions?path=tajne.bin").1["items"].as_array().unwrap().len()), (404, 0));

    // Limit: plik się nie mieści, ale reszta zmian przechodzi, a usunięcia zawsze.
    let big: Vec<u8> = (0..500_000u32).map(|i| (i.wrapping_mul(2654435761) >> 11) as u8).collect();
    fs::write(ro.join("duży.bin"), &big).unwrap();
    fs::write(ro.join("notatka"), "x").unwrap();
    let st = o.sync().unwrap();
    assert_eq!((st.uploaded_files, st.over_quota, o.pending()), (1, 1, vec!["duży.bin"]));
    let huge = fs::File::create(ro.join("ogromny.bin")).unwrap();
    huge.set_len(20_000_000).unwrap();
    drop(huge);
    let st = o.sync().unwrap();
    assert_eq!((st.over_quota, st.bytes_up), (2, 0), "bez próby wysyłania");
    fs::remove_file(ro.join("ogromny.bin")).unwrap();
    fs::remove_file(ro.join("moje.bin")).unwrap();
    assert_eq!(o.sync().unwrap().deleted_remote, 1);
    let me = ola.get("/api/me").1;
    assert_eq!((&me["used"], &me["limit"]), (&json!(700_001), &json!(1_000_000)), "kosz zajmuje miejsce");
    ola.post("/api/empty_trash", json!({ "path": "" }));
    assert_eq!(o.sync().unwrap().uploaded_files, 1);
    assert!(o.pending().is_empty());

    // Ranga i limit zmieniają się od razu; właściciela serwera nikt inny nie ruszy.
    let users = admin.get("/api/admin/users").1["users"].clone();
    let id = |mail: &str| users.as_array().unwrap().iter().find(|u| u["email"] == mail).unwrap()["id"].clone();
    let edit = |h: &Http, mail: &str, extra: Value| {
        let mut v = json!({ "id": id(mail), "email": mail, "name": "Ola", "quota": 1000 });
        v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        h.post("/api/admin/edit_user", v).0
    };
    assert_eq!(edit(&admin, "ola@dom.pl", json!({ "admin": true })), 200);
    assert_eq!((ola.get("/api/admin/users").0, &ola.get("/api/me").1["limit"]), (200, &Value::Null));
    assert_eq!(edit(&ola, "szef@dom.pl", json!({ "admin": false })), 403);
    assert_eq!(ola.post("/api/admin/link", json!({ "id": id("szef@dom.pl") })).0, 403);
    assert_eq!(ola.post("/api/admin/delete_user", json!({ "id": id("szef@dom.pl") })).0, 403);
    assert_eq!(edit(&admin, "szef@dom.pl", json!({ "admin": false })), 400);
    assert_eq!(edit(&admin, "ola@dom.pl", json!({})), 200);
    assert_eq!(ola.get("/api/admin/users").0, 403);

    // Zablokowanie: panel i urządzenie tracą dostęp od razu, pliki na komputerze zostają.
    assert_eq!(edit(&admin, "ola@dom.pl", json!({ "blocked": true })), 200);
    assert_eq!(ola.get("/api/me").0, 401);
    assert!(login(&server, "ola@dom.pl", "hasło oli!", "x").is_err());
    let err = (0..3).find_map(|_| o.sync().err().map(|e| format!("{e:#}")).filter(|e| e.contains("nie zna już"))).unwrap();
    assert!(err.contains("nie zna już") && ro.join("duży.bin").exists());
    assert_eq!(edit(&admin, "ola@dom.pl", json!({})), 200);
    o.sync().unwrap();
    assert_eq!(ola.get("/api/me").0, 200);

    // Poczta: najpierw próba, potem zaproszenia i odzyskiwanie hasła.
    let (port, mails) = mailbox();
    let mail = json!({ "host": "127.0.0.1", "port": port, "security": "none", "from": "broc@dom.pl", "address": "http://panel:7421/" });
    let mut wrong = mail.clone();
    wrong["port"] = json!(1);
    assert_eq!(admin.post("/api/admin/mail", wrong).0, 400);
    assert_eq!(admin.get("/api/admin/mail").1, Value::Null);
    assert_eq!(admin.post("/api/admin/mail", mail).0, 200);
    let wait = || mails.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
    assert!(wait().contains("szef@dom.pl"));
    assert_eq!(anyone.post("/api/forgot", json!({ "email": "nikt@dom.pl" })).0, 200, "nie zdradza, że konta nie ma");
    assert_eq!(anyone.post("/api/forgot", json!({ "email": "OLA@dom.pl" })).0, 200);
    let m = wait();
    assert!(m.contains("To: ola@dom.pl"), "{m}");
    let fresh = enter("/api/use_code", json!({ "code": code_in(&m), "password": "nowe hasło oli" }));
    assert_eq!((fresh.get("/api/me").0, ola.get("/api/me").0), (200, 401), "stare logowania wygasły");
    assert_eq!(anyone.post("/api/login", json!({ "email": "ola@dom.pl", "password": "hasło oli!" })).0, 403);
    o.sync().unwrap(); // urządzenie ma własny klucz
    assert_eq!(fresh.post("/api/password", json!({ "old": "nie to", "password": "jeszcze inne" })).0, 403);

    // Odłączenie urządzenia i usunięcie konta.
    let dev = fresh.get("/api/me").1["devices"][0]["id"].clone();
    assert_eq!(admin.post("/api/remove_device", json!({ "id": dev })).0, 404, "cudze urządzenie");
    assert_eq!(fresh.post("/api/remove_device", json!({ "id": dev })).0, 200);
    assert!(o.sync().is_err() && o.sync().is_err());
    drop(o);
    let spaces = || fs::read_dir(d.path().join("srv/spaces")).unwrap().count();
    assert_eq!(spaces(), 1);
    assert_eq!(admin.post("/api/admin/delete_user", json!({ "id": id("ola@dom.pl") })).0, 200);
    assert_eq!((spaces(), fresh.get("/api/me").0), (0, 401));
    b.sync().unwrap();
    a.sync().unwrap();

    // Zgadywanie hasła: po dziesięciu próbach także dobre jest odrzucane.
    std::thread::scope(|s| (0..5).for_each(|_| drop(s.spawn(|| (0..2).for_each(|_| drop(anyone.post("/api/login", json!({ "email": "szef@dom.pl", "password": "zgaduję" }))))))));
    assert_eq!(anyone.post("/api/login", json!({ "email": "szef@dom.pl", "password": "hasło szefa" })).0, 429);
    // Klucz serwera odzyskuje konto właściciela.
    enter("/api/setup", json!({ "key": to_hex(&key), "password": "odzyskane hasło" }));
}
