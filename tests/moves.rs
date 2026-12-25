//! Przenoszenie, kopiowanie i zmiana nazwy w panelu oraz okna otwierane przez program.
use broccolino::client::api::{encode, Api};
use broccolino::client::{init, login, remote::Remote, Client, Config};
use broccolino::server::{Keep, Server};
use broccolino::util::to_hex;
use serde_json::{json, Value};
use std::fs;
use std::net::SocketAddr;

mod common;
use common::Http;

const PASS: &str = "testowe hasło";

fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b == b'/' { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn cookie(head: &str) -> String {
    head.split("Set-Cookie: ").nth(1).unwrap().split(';').next().unwrap().into()
}

fn enter(web: SocketAddr, path: &str, body: Value) -> Http {
    let (code, v, head) = Http(web, String::new()).post(path, body);
    assert_eq!(code, 200, "{path} {v}");
    Http(web, cookie(&head))
}

struct Env {
    dir: tempfile::TempDir,
    addr: SocketAddr,
    web: SocketAddr,
    ala: Http,
    /// Ma limit miliona bajtów.
    ola: Http,
}

fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::bind(&dir.path().join("srv"), "127.0.0.1:0", Keep::default()).unwrap();
    let (addr, web, key) = (s.addr(), s.web("127.0.0.1:0").unwrap(), s.key());
    std::thread::spawn(move || s.run());
    let ala = enter(web, "/api/setup", json!({ "key": to_hex(&key), "email": "ala@d.pl", "name": "Ala", "password": PASS }));
    let r = ala.post("/api/admin/add_user", json!({ "email": "ola@d.pl", "name": "Ola", "quota": 1_000_000 })).1;
    let ola = enter(web, "/api/use_code", json!({ "code": r["code"], "password": PASS }));
    Env { dir, addr, web, ala, ola }
}

fn put(h: &Http, path: &str, body: &str) {
    let (code, _, b) = h.raw("PUT", &format!("/api/put?path={}", enc(path)), "X-Broccolino: 1\r\n", body);
    assert_eq!(code, 200, "{path} {}", String::from_utf8_lossy(&b));
}

fn names(h: &Http, path: &str, link: &str) -> Vec<String> {
    let v = h.get(&format!("/api/list?path={}&link={link}", enc(path))).1;
    let mut v: Vec<String> = v.as_array().unwrap_or(&vec![]).iter().map(|x| x["name"].as_str().unwrap().into()).collect();
    v.sort();
    v
}

#[test]
fn paste_and_rename() {
    let e = env();
    let ala = &e.ala;
    for d in ["Dom", "Dom/Zdjęcia", "Praca"] {
        assert_eq!(ala.post("/api/mkdir", json!({ "path": d })).0, 200);
    }
    put(ala, "Dom/a.txt", "raz");
    put(ala, "Dom/Zdjęcia/kot.png", "kot");
    put(ala, "Praca/A.txt", "inny");
    let paste = |h: &Http, paths: &[&str], to: &str, copy: bool| h.post("/api/paste", json!({ "paths": paths, "to": to, "copy": copy }));

    // Przeniesienie z zajętą nazwą nie zastępuje pliku, a historia idzie za nim.
    let r = paste(ala, &["Dom/a.txt"], "Praca", false);
    assert_eq!((r.0, &r.1["items"]), (200, &json!([["Dom/a.txt", "Praca/a (2).txt"]])));
    let v = ala.get(&format!("/api/versions?path={}", enc("Praca/a (2).txt"))).1;
    assert_eq!(v["items"].as_array().unwrap().len(), 2, "{v}");
    assert_eq!(ala.get("/api/trash").1["items"], json!([]));

    // Folder razem z zawartością; to, co zaznaczono też w środku, idzie z nim tylko raz.
    let r = paste(ala, &["Dom/Zdjęcia", "Dom/Zdjęcia/kot.png"], "Praca", true);
    assert_eq!(r.1["items"], json!([["Dom/Zdjęcia", "Praca/Zdjęcia"]]));
    assert_eq!((names(ala, "Praca/Zdjęcia", ""), names(ala, "Dom/Zdjęcia", "")), (vec!["kot.png".to_string()], vec!["kot.png".to_string()]));
    // Kopia w tym samym miejscu, przeniesienie w to samo miejsce i do głównego folderu.
    assert_eq!(paste(ala, &["Praca/Zdjęcia/kot.png"], "Praca/Zdjęcia", true).1["items"][0][1], "Praca/Zdjęcia/kot (2).png");
    assert_eq!(paste(ala, &["Praca/Zdjęcia/kot.png"], "Praca/Zdjęcia", false).1["items"], json!([]));
    assert_eq!(paste(ala, &["Praca/Zdjęcia/kot.png", "Dom/Zdjęcia/kot.png"], "", false).0, 200);
    assert_eq!(names(ala, "", ""), ["Dom", "Praca", "kot (2).png", "kot.png"]);
    for (paths, to, code) in [(["Dom"], "Dom/Zdjęcia", 400), (["Dom"], "Dom", 400), (["brak"], "Dom", 404), ([""], "Dom", 400), (["Dom"], "brak", 404), (["Dom/../x"], "", 404)] {
        assert_eq!(paste(ala, &paths, to, false).0, code, "{paths:?} → {to}");
        assert_eq!(paste(ala, &paths, to, true).0, code, "{paths:?} → {to}");
    }

    let rename = |h: &Http, path: &str, name: &str, link: &str| h.post("/api/rename", json!({ "path": path, "name": name, "link": link }));
    assert_eq!(rename(ala, "Praca/Zdjęcia", "zdjęcia", "").1["items"], json!([["Praca/Zdjęcia", "Praca/zdjęcia"]]));
    assert_eq!(names(ala, "Praca/zdjęcia", ""), ["kot (2).png"]);
    assert_eq!(rename(ala, "kot.png", "KOT (2).png", "").0, 409);
    for bad in ["", "a/b", "CON", "a:b", "..", ".broccolino"] {
        assert_eq!(rename(ala, "kot.png", bad, "").0, 400, "{bad}");
    }

    // Cudzy folder: bez prawa edycji można go tylko skopiować albo przestawić u siebie w całości.
    let share = |perms: i64| assert_eq!(ala.post("/api/share", json!({ "paths": ["Praca"], "email": "ola@d.pl", "perms": perms })).0, 200);
    share(3);
    assert_eq!((paste(&e.ola, &["Praca/A.txt"], "", false).0, rename(&e.ola, "Praca/A.txt", "b", "").0, paste(&e.ola, &["Praca/A.txt"], "Praca", true).0), (403, 403, 403));
    assert_eq!((paste(&e.ola, &["Praca/A.txt"], "", true).0, rename(&e.ola, "Praca", "Od Ali", "").0), (200, 200));
    assert_eq!((names(&e.ola, "", ""), names(ala, "Praca", "").len()), (vec!["A.txt".to_string(), "Od Ali".into()], 3));
    // Limit liczy się u tego, do kogo trafia plik.
    put(ala, "Praca/duży", &"x".repeat(1_100_000));
    assert_eq!(paste(&e.ola, &["Od Ali/duży"], "", true).0, 507);
    assert_eq!(names(&e.ola, "", "").len(), 2);

    // Link: w folderze wolno porządkować tylko z prawem edycji, a nad nim nigdy.
    let link = |paths: &[&str], perms: i64| ala.post("/api/link", json!({ "paths": paths, "perms": perms })).1["token"].as_str().unwrap().to_string();
    let anon = Http(e.web, String::new());
    let (look, edit, list) = (link(&["Dom"], 3), link(&["Dom"], 23), link(&["Dom", "kot.png"], 23));
    assert_eq!(rename(&anon, "Zdjęcia", "x", &look).0, 403);
    assert_eq!(rename(&anon, "Zdjęcia", "Foto", &edit).0, 200);
    assert_eq!(anon.post("/api/paste", json!({ "paths": ["Foto"], "to": "", "copy": true, "link": edit })).1["items"], json!([["Foto", "Foto (2)"]]));
    assert_eq!(names(ala, "Dom", ""), ["Foto", "Foto (2)"]);
    assert_eq!((rename(&anon, "kot.png", "x.png", &list).0, rename(&anon, "Dom", "x", &list).0, rename(&anon, "", "x", &edit).0), (400, 400, 400));
    assert_eq!(anon.post("/api/paste", json!({ "paths": ["Dom/Foto"], "to": "", "copy": false, "link": list })).0, 404);
}

#[test]
fn program_windows() {
    let e = env();
    let (server, root) = (e.addr.to_string(), e.dir.path().join("a"));
    e.ala.post("/api/mkdir", json!({ "path": "Dom" }));
    let key = login(&server, "ala@d.pl", PASS, "laptop").unwrap();
    init(&root, &Config { server: server.clone(), remote: "/Dom".into(), device: "laptop".into(), key }).unwrap();
    fs::write(root.join("ż b.txt"), "x").unwrap();
    Client::open(&root).unwrap().sync().unwrap();

    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        assert!(fs::metadata(root.join(".broccolino")).unwrap().file_attributes() & 2 != 0, "folder programu ma być ukryty");
    }

    let me = Remote::open(&root).unwrap().account().unwrap();
    assert_eq!((me.name.as_str(), me.email.as_str(), me.avatar.len(), me.used, me.limit), ("Ala", "ala@d.pl", 24, 1, None));

    let w = Remote::open(&root).unwrap().window().unwrap();
    assert_eq!(w.web, format!("http://{}", e.web));
    let url = w.url("wersje", &["ż b.txt".into()], true);
    assert_eq!(url, format!("{}/#/okno/{}/wersje/Dom%2F%C5%BC%20b.txt", w.web, w.code));
    assert_eq!(w.url("kosz", &[], false), format!("{}/#/okno/-{}/kosz", w.web, w.code));

    // Tymi samymi poleceniami posługują się okna udostępniania i wersji.
    let api = Api::open(&root).unwrap();
    let path = api.path("ż b.txt");
    assert_eq!(path, "Dom/ż b.txt");
    let l = api.post("link", &json!({ "paths": [path], "perms": 3, "until": null })).unwrap();
    assert!(api.link(l["token"].as_str().unwrap()).starts_with(&format!("{}/s/", w.web)));
    assert_eq!(api.get("links").unwrap()[0]["items"][0]["path"], "Dom/ż b.txt");
    let v = api.get(&format!("versions?path={}", encode(&path))).unwrap();
    let to = e.dir.path().join("wersja.txt");
    api.save(&path, v["items"][0]["rev"].as_u64(), &to).unwrap();
    assert_eq!(fs::metadata(&to).unwrap().len(), v["items"][0]["size"].as_u64().unwrap());
    let err = api.get("versions?path=../x").and_then(|_| api.post("admin/users", &json!({}))).unwrap_err().to_string();
    assert!(!err.is_empty() && api.save("Dom/nie ma", None, &e.dir.path().join("x")).is_err() && !e.dir.path().join("x").exists());

    // Kod działa raz i wpuszcza do plików, ale nie do konta ani administracji.
    let anon = Http(e.web, String::new());
    let (code, _, head) = anon.post("/api/window", json!({ "code": w.code }));
    assert_eq!((code, anon.post("/api/window", json!({ "code": w.code })).0, anon.post("/api/window", json!({})).0), (200, 410, 410));
    let win = Http(e.web, cookie(&head));
    let state = win.get("/api/state").1;
    assert!(state["window"] == true && state["user"]["name"] == "Ala" && e.ala.get("/api/state").1["window"] == false);
    assert_eq!((names(&win, "Dom", ""), win.get("/api/shares").0, win.get("/api/trash").0), (vec!["ż b.txt".to_string()], 200, 200));
    assert_eq!(win.get("/api/admin/users").0, 403);
    for p in ["admin/add_user", "admin/mail", "password", "add_dav", "remove_dav", "remove_device"] {
        assert_eq!(win.post(&format!("/api/{p}"), json!({ "old": PASS, "password": "nowe hasło 123", "name": "x" })).0, 403, "{p}");
    }
    // Odłączone urządzenie traci też swoje okna.
    let id = e.ala.get("/api/me").1["devices"][0]["id"].clone();
    assert_eq!(e.ala.post("/api/remove_device", json!({ "id": id })).0, 200);
    assert_eq!((win.get("/api/shares").0, win.get("/api/state").1["user"].clone()), (401, Value::Null));
}
