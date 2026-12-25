//! Linki, uprawnienia, pliki zapisywane w panelu i łączenie się programu przez port panelu.
use broccolino::client::{init, login, Client, Config};
use broccolino::server::{Keep, Server};
use broccolino::util::to_hex;
use serde_json::{json, Value};
use std::fs;
use std::net::SocketAddr;

mod common;
use common::Http;

const PASS: &str = "testowe hasło";
const VIEW: i64 = 1;
const DOWNLOAD: i64 = 2;
const EDIT: i64 = 4;
const SHARE: i64 = 8;
const UPLOAD: i64 = 16;

struct Env {
    _dir: tempfile::TempDir,
    web: SocketAddr,
    ala: Http,
    ola: Http,
    jan: Http,
    a: Client,
    root: std::path::PathBuf,
}

fn enter(web: SocketAddr, path: &str, body: Value) -> Http {
    let (code, v, head) = Http(web, String::new()).post(path, body);
    assert_eq!(code, 200, "{path} {v}");
    Http(web, head.split("Set-Cookie: ").nth(1).unwrap().split(';').next().unwrap().into())
}

/// Ala ma pliki na komputerze połączonym przez port panelu; Ola i Jan mają puste konta.
fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::bind(&dir.path().join("srv"), "127.0.0.1:0", Keep::default()).unwrap();
    let web = s.web("127.0.0.1:0").unwrap();
    let key = s.key();
    std::thread::spawn(move || s.run());
    let ala = enter(web, "/api/setup", json!({ "key": to_hex(&key), "email": "ala@d.pl", "name": "ala", "password": PASS }));
    let add = |n: &str, quota: Value| {
        let r = ala.post("/api/admin/add_user", json!({ "email": format!("{n}@d.pl"), "name": n, "quota": quota })).1;
        enter(web, "/api/use_code", json!({ "code": r["code"], "password": PASS }))
    };
    let (ola, jan) = (add("ola", json!(1_000_000)), add("jan", Value::Null));
    let root = dir.path().join("ala");
    fs::create_dir_all(root.join("Dom/Zdjęcia/puste")).unwrap();
    let server = format!("http://{web}");
    let key = login(&server, "ala@d.pl", PASS, "laptop").unwrap();
    init(&root, &Config { server, remote: "/".into(), device: "laptop".into(), key }).unwrap();
    fs::write(root.join("Dom/Zdjęcia/kot.png"), b"\x89PNG kot").unwrap();
    fs::write(root.join("Dom/Zdjęcia/x.svg"), "<svg/>").unwrap();
    fs::write(root.join("Dom/lista.md"), "# Lista").unwrap();
    fs::write(root.join("Dom/duży.bin"), vec![7; 3_000_000]).unwrap();
    let mut a = Client::open(&root).unwrap();
    a.sync().unwrap();
    Env { _dir: dir, web, ala, ola, jan, a, root }
}

fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn put(h: &Http, path: &str, more: &str, body: &str) -> (u16, Value) {
    let (code, _, b) = h.raw("PUT", &format!("/api/put?path={}{more}", enc(path)), "X-Broccolino: 1\r\n", body);
    (code, serde_json::from_slice(&b).unwrap_or_default())
}

fn names(h: &Http, args: &str) -> Vec<String> {
    let mut v: Vec<String> = h.get(&format!("/api/list?{args}")).1.as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap().into()).collect();
    v.sort();
    v
}

impl Env {
    fn link(&self, body: Value) -> String {
        let (code, v, _) = self.ala.post("/api/link", body);
        assert_eq!(code, 200, "{v}");
        v["token"].as_str().unwrap().into()
    }
    fn share(&self, by: &Http, to: &str, path: &str, perms: i64) -> u16 {
        by.post("/api/share", json!({ "paths": [path], "email": format!("{to}@d.pl"), "perms": perms })).0
    }
}

#[test]
fn files_made_in_the_browser() {
    let mut e = env();
    // Edytor: obca zmiana nie ginie pod naszą.
    let (code, head, body) = e.ala.raw("GET", "/api/view?path=Dom%2Flista.md", "", "");
    assert!(code == 200 && body == b"# Lista" && head.contains("application/octet-stream"));
    // Duże i nietypowe pliki panel czyta kawałkami.
    let part = |q: &str| e.ala.raw("GET", &format!("/api/view?path=Dom%2Flista.md&{q}"), "", "");
    let (code, h, b) = part("from=2&len=3");
    assert!(code == 200 && b == b"Lis" && h.contains("X-Size: 7") && h.contains("octet-stream"), "{h}");
    assert_eq!((part("from=5&len=99").2, part("from=99&len=9").2, part("from=x&len=1").0 != 200), (b"ta".to_vec(), vec![], true));
    let rev: u64 = head.split("X-Rev: ").nth(1).unwrap().split("\r\n").next().unwrap().parse().unwrap();
    let (code, v) = put(&e.ala, "Dom/lista.md", &format!("&base={rev}"), "# Lista\n- mleko");
    assert!(code == 200 && v["rev"].as_u64().unwrap() > rev, "{v}");
    assert_eq!(put(&e.ala, "Dom/lista.md", &format!("&base={rev}"), "stare").0, 409);
    e.a.sync().unwrap();
    assert_eq!(fs::read_to_string(e.root.join("Dom/lista.md")).unwrap(), "# Lista\n- mleko");

    // Nowe pliki i foldery; zajęta nazwa dostaje numer, także gdy różni się wielkością liter.
    assert_eq!(put(&e.ala, "Dom/lista.md", "", "").1["path"], "Dom/lista (2).md");
    assert_eq!(put(&e.ala, "Dom/LISTA.md", "", "x").1["path"], "Dom/LISTA (3).md");
    assert_eq!(e.ala.post("/api/mkdir", json!({ "path": "Dom/Nowy" })).0, 200);
    assert_eq!(e.ala.post("/api/mkdir", json!({ "path": "Dom/Nowy" })).0, 409);
    for bad in ["Dom/a:b", "Dom/../x", "", "Dom/", "CON.txt", ".broccolino", "Dom/x "] {
        assert_eq!(put(&e.ala, bad, "", "x").0, 400, "{bad}");
    }
    assert_eq!(put(&e.ala, "Nie ma/x", "", "x").0, 404);
    assert_eq!(e.ala.raw("PUT", "/api/put?path=x", "", "x").0, 403, "żądanie obcej strony");
    e.a.sync().unwrap();
    assert!(e.root.join("Dom/Nowy").is_dir() && e.root.join("Dom/lista (2).md").metadata().unwrap().len() == 0);
    // Limit miejsca.
    let big = "x".repeat(700_000);
    assert_eq!(put(&e.ola, "a", "", &big).0, 200);
    assert_eq!(put(&e.ola, "b", "", &big).0, 413);

    // Obraz wolno pokazać, ale nic, co mogłoby działać jak strona.
    assert!(e.ala.raw("GET", &format!("/api/view?path={}", enc("Dom/Zdjęcia/kot.png")), "", "").1.contains("image/png"));
    assert!(e.ala.raw("GET", &format!("/api/view?path={}", enc("Dom/Zdjęcia/x.svg")), "", "").1.contains("octet-stream"));

    // Folder i kilka pozycji naraz jako ZIP o zapowiedzianym rozmiarze.
    let (code, head, zip) = e.ala.raw("GET", "/api/download?path=Dom", "", "");
    assert!(code == 200 && head.contains("Dom.zip") && head.contains(&format!("Content-Length: {}", zip.len())), "{head}");
    let has = |z: &[u8], n: &str| z.windows(n.len()).any(|w| w == n.as_bytes());
    assert!(zip.starts_with(b"PK\x03\x04") && has(&zip, "Dom/Zdjęcia/puste/") && zip.len() > 3_000_000);
    let id = e.ala.post("/api/pick", json!({ "paths": ["Dom/lista.md", "Dom/Zdjęcia"] })).1["pick"].as_str().unwrap().to_string();
    let zip = e.ala.raw("GET", &format!("/api/download?pick={id}"), "", "").2;
    assert!(has(&zip, "lista.md") && has(&zip, "Zdjęcia/kot.png") && !has(&zip, "duży"));
    assert_eq!(e.ola.get(&format!("/api/download?pick={id}")).0, 410);

    // Wspólne usuwanie: folder razem z czymś w jego środku.
    assert_eq!(e.ala.post("/api/delete", json!({ "paths": ["Dom/Zdjęcia/kot.png", "Dom/Zdjęcia", "Dom/lista.md"] })).1["count"], 2);
    e.a.sync().unwrap();
    assert!(!e.root.join("Dom/Zdjęcia").exists() && e.root.join("Dom/duży.bin").exists());
}

#[test]
fn public_links_give_exactly_what_they_say() {
    let mut e = env();
    let anyone = Http(e.web, String::new());
    let token = e.link(json!({ "paths": ["Dom/Zdjęcia"], "perms": VIEW }));
    let l = format!("link={token}");
    assert_eq!(anyone.raw("GET", &format!("/s/{token}"), "", "").0, 200);
    let info = anyone.get(&format!("/api/link?{l}")).1;
    assert_eq!((&info["title"], &info["perms"], &info["from"]), (&json!("Zdjęcia"), &json!(VIEW), &json!("ala")));
    assert_eq!(names(&anyone, &l), ["kot.png", "puste", "x.svg"]);
    // Oglądanie to nie pobieranie ani zmienianie, a poza folder nie da się wyjść.
    assert_eq!(anyone.raw("GET", &format!("/api/view?path=kot.png&{l}"), "", "").2, b"\x89PNG kot");
    assert_eq!(anyone.get(&format!("/api/download?path=kot.png&{l}")).0, 403);
    assert_eq!(put(&anyone, "n", &format!("&{l}"), "x").0, 403);
    assert_eq!(anyone.post("/api/delete", json!({ "paths": ["kot.png"], "link": token })).0, 403);
    assert_eq!(anyone.post("/api/mkdir", json!({ "path": "n", "link": token })).0, 403);
    for p in ["..%2Flista.md", "..", "%2F", "Dom%2Flista.md"] {
        assert_ne!(anyone.get(&format!("/api/view?path={p}&{l}")).0, 200, "{p}");
    }
    for p in ["overview", "shares", "links", "me", "recent", "trash", "people?q=al"] {
        assert_eq!(anyone.get(&format!("/api/{p}{}{l}", if p.contains('?') { "&" } else { "?" })).0, 401, "{p}");
    }
    assert_eq!(anyone.raw("GET", &format!("/s/{token}/open/kot.png"), "", "").2, b"\x89PNG kot");
    assert_eq!(anyone.raw("GET", &format!("/s/{token}/open/x.svg"), "", "").0, 303);
    assert_eq!(anyone.raw("GET", &format!("/s/{token}/get/kot.png"), "", "").0, 303);

    // Zmiana uprawnień istniejącego linku; adres zostaje ten sam.
    let id = e.ala.get("/api/links").1[0]["id"].clone();
    assert_eq!(e.link(json!({ "id": id, "perms": VIEW | DOWNLOAD | EDIT | SHARE })), token);
    assert_eq!(e.ola.post("/api/link", json!({ "id": id, "perms": 31 })).0, 404, "cudzy link");
    assert_eq!(anyone.raw("GET", &format!("/s/{token}/get/kot.png"), "", "").2, b"\x89PNG kot");
    assert!(anyone.raw("GET", &format!("/s/{token}/get/Zdjecia.zip"), "", "").2.starts_with(b"PK"));
    assert_eq!(put(&anyone, "puste/od gościa.txt", &format!("&{l}"), "cześć").0, 200);
    assert_eq!(anyone.post("/api/delete", json!({ "paths": ["x.svg"], "link": token })).0, 200);
    assert_ne!(anyone.post("/api/delete", json!({ "paths": [""], "link": token })).0, 200, "sam folder zostaje");
    assert_eq!(anyone.post("/api/link", json!({ "paths": ["kot.png"], "perms": 1, "link": token })).0, 401);
    assert_eq!(e.ola.post("/api/link", json!({ "paths": ["kot.png"], "perms": 1, "link": token })).0, 403, "link nie daje prawa do udostępniania");
    e.a.sync().unwrap();
    assert!(e.root.join("Dom/Zdjęcia/puste/od gościa.txt").exists() && !e.root.join("Dom/Zdjęcia/x.svg").exists());

    // Link idzie za folderem, któremu zmieniono nazwę na komputerze.
    fs::rename(e.root.join("Dom/Zdjęcia"), e.root.join("Dom/Foto")).unwrap();
    e.a.sync().unwrap();
    assert_eq!(names(&anyone, &l), ["kot.png", "puste"]);
    assert_eq!(e.ala.get("/api/links").1[0]["items"][0]["path"], "Dom/Foto");

    // Samo wysyłanie: skrzynka, do której się wrzuca, ale nie zagląda.
    let drop = e.link(json!({ "paths": ["Dom/Foto/puste"], "perms": UPLOAD }));
    assert_eq!(put(&anyone, "praca.txt", &format!("&link={drop}"), "1").0, 200);
    assert_eq!(put(&anyone, "praca.txt", &format!("&link={drop}"), "2").0, 200);
    assert_eq!(anyone.get(&format!("/api/list?link={drop}")).0, 403);
    assert_eq!(anyone.get(&format!("/api/view?path=praca.txt&link={drop}")).0, 403);

    // Kilka plików z różnych miejsc w jednym linku.
    let many = e.link(json!({ "paths": ["Dom/lista.md", "Dom/Foto/kot.png"], "perms": VIEW | DOWNLOAD }));
    assert_eq!(names(&anyone, &format!("link={many}")), ["kot.png", "lista.md"]);
    assert_eq!(anyone.get(&format!("/api/view?path=duży.bin&link={many}").replace('ż', "%C5%BC")).0, 404);

    // Hasło i termin.
    let secret = e.link(json!({ "paths": ["Dom/lista.md"], "perms": VIEW | DOWNLOAD, "password": "sezam" }));
    assert_eq!(anyone.get(&format!("/api/link?link={secret}")).1, json!({ "locked": true }));
    assert_eq!(anyone.get(&format!("/api/list?link={secret}")).0, 423);
    assert_eq!(anyone.raw("GET", &format!("/s/{secret}/get/lista.md"), "", "").0, 303);
    assert_eq!(anyone.post("/api/unlock", json!({ "link": secret, "password": "nie" })).0, 403);
    let head = anyone.post("/api/unlock", json!({ "link": secret, "password": "sezam" })).2;
    let opened = Http(e.web, head.split("Set-Cookie: ").nth(1).unwrap().split(';').next().unwrap().into());
    assert_eq!(opened.raw("GET", &format!("/s/{secret}/get/lista.md"), "", "").2, b"# Lista");
    let old = e.link(json!({ "paths": ["Dom/lista.md"], "perms": VIEW, "until": 1000 }));
    assert_eq!(anyone.get(&format!("/api/list?link={old}")).0, 410);
    // Nowy termin ożywia wygasły link pod tym samym adresem.
    let all = e.ala.get("/api/links").1;
    let l_old = all.as_array().unwrap().iter().find(|l| l["token"] == old.as_str()).unwrap();
    assert_eq!(l_old["dead"], true);
    let r = e.ala.post("/api/link", json!({ "id": l_old["id"], "perms": VIEW, "until": 9_999_999_999i64 }));
    assert_eq!((r.0, &r.1["token"], anyone.get(&format!("/api/list?link={old}")).0), (200, &json!(old), 200));

    // Usunięty link przestaje działać od razu.
    assert_eq!(e.ola.post("/api/unlink", json!({ "id": id })).0, 404);
    assert_eq!(e.ala.post("/api/unlink", json!({ "id": id })).0, 200);
    assert_eq!(anyone.get(&format!("/api/list?{l}")).0, 410);
    assert_eq!(anyone.get("/api/list?link=zgaduj").0, 410);
}

#[test]
fn people_get_exactly_the_rights_they_were_given() {
    let e = env();
    // Folder tylko do oglądania i pojedynczy plik są w panelu, a nie w drzewie.
    assert_eq!(e.share(&e.ala, "ola", "Dom/Zdjęcia", VIEW), 200);
    assert_eq!(e.share(&e.ala, "ola", "Dom/lista.md", VIEW | EDIT), 200);
    assert!(names(&e.ola, "").is_empty());
    let given = e.ola.get("/api/links").1;
    let token = |n: &str| given.as_array().unwrap().iter().find(|l| l["items"][0]["name"] == n).unwrap()["token"].as_str().unwrap().to_string();
    let (photos, list) = (token("Zdjęcia"), token("lista.md"));
    assert!(given[0]["incoming"] == true && given[0]["from"]["name"] == "ala" && given[0]["items"][0]["path"].is_null());
    assert_eq!(e.ola.raw("GET", &format!("/api/view?path=kot.png&link={photos}"), "", "").0, 200);
    assert_eq!(e.ola.get(&format!("/api/download?path=kot.png&link={photos}")).0, 403);
    assert_eq!((e.jan.get(&format!("/api/list?link={photos}")).0, Http(e.web, String::new()).get(&format!("/api/list?link={photos}")).0), (410, 401));
    let head = e.ola.raw("GET", &format!("/api/view?path=lista.md&link={list}"), "", "").1;
    let rev = head.split("X-Rev: ").nth(1).unwrap().split("\r\n").next().unwrap();
    assert_eq!(put(&e.ola, "lista.md", &format!("&link={list}&base={rev}"), "od oli").0, 200);
    assert_eq!(e.ala.raw("GET", "/api/view?path=Dom%2Flista.md", "", "").2, b"od oli");

    // Zgoda na pobieranie zamienia folder w zwykły, a jej cofnięcie z powrotem.
    assert_eq!(e.share(&e.ala, "ola", "Dom/Zdjęcia", VIEW | DOWNLOAD | UPLOAD | SHARE), 200);
    assert_eq!((names(&e.ola, ""), e.ola.get("/api/links").1.as_array().unwrap().len()), (vec!["Zdjęcia".to_string()], 1));
    // Dodawać wolno, a zmieniać i usuwać nie.
    assert_eq!(put(&e.ola, "Zdjęcia/nowe.txt", "", "x").0, 200);
    assert_eq!(names(&e.ala, &format!("path={}", enc("Dom/Zdjęcia"))).len(), 4);
    let rev = e.ola.get(&format!("/api/versions?path={}", enc("Zdjęcia/kot.png"))).1["items"][0]["rev"].clone();
    assert_eq!(put(&e.ola, "Zdjęcia/kot.png", &format!("&base={rev}"), "x").0, 403);
    assert_eq!(e.ola.post("/api/delete", json!({ "paths": ["Zdjęcia/kot.png"] })).0, 403);

    // Dalej wolno udostępnić najwyżej tyle, ile się ma.
    assert_eq!(e.share(&e.ola, "jan", "Zdjęcia", VIEW | DOWNLOAD | EDIT), 409);
    assert_eq!(e.share(&e.ola, "ala", "Zdjęcia", VIEW | DOWNLOAD), 409);
    assert_eq!(e.share(&e.ola, "jan", "Zdjęcia", VIEW | DOWNLOAD | UPLOAD), 200);
    assert_eq!(e.share(&e.jan, "ola", "Zdjęcia", VIEW), 403);
    assert_eq!(names(&e.jan, "path=Zdj%C4%99cia").len(), 4);
    let (code, v, _) = e.ola.post("/api/link", json!({ "paths": ["Zdjęcia/kot.png"], "perms": VIEW | DOWNLOAD }));
    assert_eq!(code, 200, "{v}");
    let public = format!("/s/{}/get/kot.png", v["token"].as_str().unwrap());
    let anyone = Http(e.web, String::new());
    assert_eq!(anyone.raw("GET", &public, "", "").0, 200);
    assert_eq!(e.ala.get("/api/shares").1[0]["guests"].as_array().unwrap().len(), 2, "właściciel widzi wszystkich");
    // Mniej praw dla Oli to mniej praw dla Jana.
    assert_eq!(e.share(&e.ala, "ola", "Dom/Zdjęcia", VIEW | DOWNLOAD | SHARE), 200);
    assert_eq!(e.jan.get("/api/shares").1[0]["perms"], VIEW | DOWNLOAD);
    assert_eq!(e.share(&e.ala, "ola", "Dom/Zdjęcia", VIEW | DOWNLOAD), 200);
    assert!(names(&e.jan, "").is_empty());
    assert_eq!(anyone.raw("GET", &public, "", "").0, 303);
    assert_eq!(e.share(&e.ala, "ola", "Dom/Zdjęcia", VIEW), 200);
    assert!(names(&e.ola, "").is_empty() && e.ala.get("/api/shares").1.as_array().unwrap().is_empty());

    // Udostępnianie dalej tego, co widać tylko w panelu, znika razem ze źródłem.
    assert_eq!(e.share(&e.ala, "ola", "Dom/lista.md", VIEW | DOWNLOAD | SHARE), 200);
    let (code, v, _) = e.ola.post("/api/link", json!({ "paths": ["lista.md"], "perms": VIEW | DOWNLOAD, "link": list }));
    assert_eq!(code, 200, "{v}");
    let public = format!("/s/{}/get/lista.md", v["token"].as_str().unwrap());
    assert_eq!(anyone.raw("GET", &public, "", "").2, b"od oli");
    let id = e.ola.get("/api/links").1.as_array().unwrap().iter().find(|l| l["token"] == list.as_str()).unwrap()["id"].clone();
    assert_eq!(e.ala.post("/api/unlink", json!({ "id": id })).0, 200);
    assert_eq!(anyone.raw("GET", &public, "", "").0, 303);

    // Brak jakiegokolwiek prawa to nie udostępnienie.
    assert_eq!(e.share(&e.ala, "ola", "Dom", 0), 400);
    assert_eq!(e.share(&e.ala, "ola", "Dom", SHARE), 400);
}

#[test]
fn program_connects_through_the_panel_port() {
    // `env` łączy się adresem http://, czyli tą samą drogą co przez proxy, tylko bez TLS.
    let mut e = env();
    fs::write(e.root.join("wielki"), vec![1; 20_000_000]).unwrap();
    e.a.sync().unwrap();
    assert_eq!(e.ala.get("/api/me").1["devices"][0]["name"], "laptop");
    assert_eq!(e.ala.get("/api/list").1[1]["size"], 20_000_000);
    // Proxy, które nie przepuszcza Upgrade.
    assert_eq!(e.ala.raw("GET", "/sync", "", "").0, 426);
    let plain = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = plain.local_addr().unwrap();
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut s, _) = plain.accept().unwrap();
        let _ = s.read(&mut [0; 2000]);
        s.write_all(b"HTTP/1.1 426 Upgrade Required\r\nContent-Length: 0\r\n\r\n").unwrap();
    });
    let err = login(&format!("http://{at}"), "ala@d.pl", PASS, "x").err().unwrap();
    assert!(format!("{err:#}").contains("Websockets"), "{err:#}");
}
