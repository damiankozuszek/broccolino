//! Dysk sieciowy WebDAV i wyszukiwanie.
use broccolino::server::{Keep, Server};
use broccolino::util::to_hex;
use serde_json::{json, Value};
use std::net::SocketAddr;

mod common;
use common::Http;

const PASS: &str = "testowe hasło";

struct Dav(Http, String);

impl Dav {
    fn new(h: &Http, read_only: bool) -> Dav {
        let r = h.post("/api/add_dav", json!({ "name": "laptop", "read_only": read_only })).1;
        let auth = base64(&format!("{}:{}", r["email"].as_str().unwrap(), r["password"].as_str().unwrap()));
        Dav(Http(h.0, String::new()), format!("Authorization: Basic {auth}\r\n"))
    }
    fn ask(&self, method: &str, path: &str, extra: &str, body: &str) -> (u16, String, String) {
        let (code, head, b) = self.0.raw(method, &format!("/dav/{}", enc(path)), &format!("{}{extra}", self.1), body);
        (code, head, String::from_utf8_lossy(&b).into_owned())
    }
    fn to(&self, method: &str, from: &str, to: &str, extra: &str) -> u16 {
        self.ask(method, from, &format!("Destination: https://pliki.example.com/dav/{}\r\n{extra}", enc(to)), "").0
    }
    fn names(&self, path: &str) -> Vec<String> {
        let (code, _, b) = self.ask("PROPFIND", path, "Depth: 1\r\n", "");
        assert_eq!(code, 207, "{b}");
        let mut v: Vec<String> = b.split("<D:displayname>").skip(2).map(|x| x.split('<').next().unwrap().into()).collect();
        v.sort();
        v
    }
}

fn base64(s: &str) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    s.as_bytes().chunks(3).map(|c| {
        let n = c.iter().fold(0u32, |a, b| a << 8 | *b as u32) << (8 * (3 - c.len()));
        (0..4).map(|i| if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' }).collect::<String>()
    }).collect()
}

fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b == b'/' { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn enter(web: SocketAddr, path: &str, body: Value) -> Http {
    let (code, v, head) = Http(web, String::new()).post(path, body);
    assert_eq!(code, 200, "{path} {v}");
    Http(web, head.split("Set-Cookie: ").nth(1).unwrap().split(';').next().unwrap().into())
}

/// Ala bez limitu miejsca i Ola z milionem bajtów.
fn env() -> (tempfile::TempDir, Http, Http) {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::bind(&dir.path().join("srv"), "127.0.0.1:0", Keep::default()).unwrap();
    let web = s.web("127.0.0.1:0").unwrap();
    let key = s.key();
    std::thread::spawn(move || s.run());
    let ala = enter(web, "/api/setup", json!({ "key": to_hex(&key), "email": "ala@d.pl", "name": "ala", "password": PASS }));
    let r = ala.post("/api/admin/add_user", json!({ "email": "ola@d.pl", "name": "ola", "quota": 1_000_000 })).1;
    let ola = enter(web, "/api/use_code", json!({ "code": r["code"], "password": PASS }));
    (dir, ala, ola)
}

#[test]
fn network_drive() {
    let (_dir, ala, _) = env();
    let d = Dav::new(&ala, false);
    // Bez hasła, z hasłem konta albo z samym ciasteczkiem panelu nie wejdzie nikt.
    let (code, head, _) = ala.raw("PROPFIND", "/dav/", "Depth: 0\r\n", "");
    assert!(code == 401 && head.contains("WWW-Authenticate: Basic"), "{head}");
    assert_eq!(ala.raw("PROPFIND", "/dav/", &format!("Authorization: Basic {}\r\n", base64(&format!("ala@d.pl:{PASS}"))), "").0, 401);
    assert!(ala.raw("OPTIONS", "/", "", "").1.contains("DAV: 1, 2"));

    // Zapis i odczyt.
    assert_eq!(d.ask("MKCOL", "Dom", "", "").0, 201);
    assert_eq!(d.ask("MKCOL", "Dom", "", "").0, 405);
    assert_eq!(d.ask("MKCOL", "brak/x", "", "").0, 409);
    assert_eq!(d.ask("PUT", "Dom/ż & b.txt", "", "0123456789").0, 201);
    assert_eq!(d.ask("PUT", "brak/x", "", "x").0, 409);
    assert_eq!(d.ask("PUT", "Dom", "", "x").0, 405);
    for bad in ["a:b", "CON", ".DS_Store", ".broccolino/x"] {
        assert!([400, 403].contains(&d.ask("PUT", bad, "", "x").0), "{bad}");
    }
    let (code, head, body) = d.ask("GET", "Dom/ż & b.txt", "", "");
    assert!(code == 200 && body == "0123456789" && head.contains("octet-stream") && head.contains("attachment"));
    let tag = head.split("ETag: ").nth(1).unwrap().split("\r\n").next().unwrap().to_string();
    assert_eq!(d.ask("GET", "dom/Ż & B.TXT", "Range: bytes=3-5\r\n", ""), (206, d.ask("GET", "Dom/ż & b.txt", "Range: bytes=3-5\r\n", "").1, "345".into()));
    assert_eq!(d.ask("GET", "Dom/ż & b.txt", "Range: bytes=10-\r\n", "").0, 416);
    assert_eq!(d.ask("GET", "Dom/ż & b.txt", &format!("If-None-Match: {tag}\r\n"), "").0, 304);
    let (code, head, body) = d.ask("HEAD", "Dom/ż & b.txt", "", "");
    assert!(code == 200 && head.contains("Content-Length: 10") && body.is_empty());
    assert_eq!(d.ask("PUT", "Dom/ż & b.txt", "If-Match: \"inna\"\r\n", "x").0, 412);
    assert_eq!(d.ask("PUT", "Dom/ż & b.txt", &format!("If-Match: {tag}\r\n"), "nowa").0, 204);
    let v = ala.get(&format!("/api/versions?path={}", enc("Dom/ż & b.txt"))).1;
    assert!(v["items"].as_array().unwrap().len() == 2 && v["items"][0]["device"] == "WebDAV · laptop", "{v}");
    assert_eq!(d.names("Dom"), ["ż &amp; b.txt"]);
    assert_eq!(d.ask("PROPFIND", "", "", "").0, 403, "całe drzewo naraz");

    // Duży plik składa się z wielu bloków; zakres przechodzi przez ich granicę.
    let big: String = (0..900_000).map(|i| format!("{i:06}")).collect();
    assert_eq!(d.ask("PUT", "duży", "", &big).0, 201);
    assert_eq!(d.ask("GET", "duży", "", "").2, big);
    for (a, b) in [(0, 0), (1_000_001, 4_800_003), (5_399_990, 5_399_999)] {
        assert_eq!(d.ask("GET", "duży", &format!("Range: bytes={a}-{b}\r\n"), "").2, big[a..=b]);
    }
    // Treść w częściach, bez podanego rozmiaru, tak jak wysyła ją Finder.
    let part = Http(ala.0, String::new());
    let (code, ..) = {
        use std::io::{Read, Write};
        let mut s = std::net::TcpStream::connect(part.0).unwrap();
        write!(s, "PUT /dav/czesci HTTP/1.1\r\nHost: x\r\nConnection: close\r\n{}Transfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n", d.1).unwrap();
        let mut b = String::new();
        s.read_to_string(&mut b).unwrap();
        (b[9..12].parse::<u16>().unwrap(), ())
    };
    assert_eq!((code, d.ask("GET", "czesci", "", "").2), (201, "abcde".into()));

    // Przenoszenie, kopiowanie i zastępowanie. Historia idzie za plikiem, a zastąpiony plik da się odzyskać.
    assert_eq!(d.to("MOVE", "Dom", "Dom/x", ""), 403);
    assert_eq!(d.to("MOVE", "Dom", "Mieszkanie", ""), 201);
    assert_eq!(d.to("COPY", "Mieszkanie", "Kopia", ""), 201);
    assert_eq!(d.to("COPY", "Mieszkanie", "Pusta", "Depth: 0\r\n"), 201);
    assert_eq!((d.names(""), d.names("Kopia"), d.names("Pusta").len()), (["Kopia", "Mieszkanie", "Pusta", "czesci", "duży"].map(String::from).to_vec(), vec!["ż &amp; b.txt".into()], 0));
    assert_eq!(d.to("MOVE", "czesci", "Kopia/ż & b.txt", "Overwrite: F\r\n"), 412);
    assert_eq!(d.to("MOVE", "czesci", "Kopia/ż & b.txt", ""), 204);
    let v = ala.get(&format!("/api/versions?path={}", enc("Kopia/ż & b.txt"))).1;
    assert_eq!(v["items"].as_array().unwrap().len(), 3, "{v}");
    assert_eq!(ala.get("/api/trash").1["items"], json!([]), "zapis przez plik tymczasowy nie zaśmieca kosza");
    assert_eq!(d.to("MOVE", "Kopia", "KOPIA", ""), 201);
    assert_eq!(d.ask("DELETE", "KOPIA", "", "").0, 204);
    assert_eq!(d.ask("DELETE", "KOPIA", "", "").0, 404);
    assert_eq!(d.ask("DELETE", "", "", "").0, 403);
    assert_eq!(ala.get("/api/trash").1["items"].as_array().unwrap().len(), 2, "usunięty plik i ten, który wcześniej zastąpiono");

    // Windows ustawia daty po zapisie.
    let (code, _, b) = d.ask("PROPPATCH", "duży", "", "<D:propertyupdate xmlns:D=\"DAV:\" xmlns:Z=\"urn:schemas-microsoft-com:\"><D:set><D:prop><Z:Win32LastModifiedTime>x</Z:Win32LastModifiedTime></D:prop></D:set></D:propertyupdate>");
    assert!(code == 207 && b.contains("200 OK"), "{b}");
}

#[test]
fn locks_rights_and_quota() {
    let (_dir, ala, ola) = env();
    let (d, other, ro) = (Dav::new(&ala, false), Dav::new(&ala, false), Dav::new(&ala, true));
    d.ask("MKCOL", "Dom", "", "");
    let info = "<D:lockinfo xmlns:D=\"DAV:\"/>";
    let (code, head, _) = d.ask("LOCK", "Dom/a.docx", "Timeout: Second-600\r\n", info);
    assert_eq!(code, 201);
    let token = head.split("Lock-Token: ").nth(1).unwrap().split("\r\n").next().unwrap().to_string();
    let mine = format!("If: ({token})\r\n");
    assert_eq!(d.ask("PUT", "Dom/a.docx", &mine, "moje").0, 204);
    assert_eq!(other.ask("PUT", "Dom/A.docx", "", "cudze").0, 423);
    assert_eq!((other.ask("DELETE", "Dom", "", "").0, other.to("MOVE", "Dom", "X", ""), other.ask("LOCK", "Dom/a.docx", "", info).0), (423, 423, 423));
    assert_eq!(other.ask("PUT", "Dom/b", "", "x").0, 201);
    assert_eq!(d.ask("LOCK", "Dom/a.docx", &mine, "").0, 200);
    assert!(d.ask("PROPFIND", "Dom/a.docx", "Depth: 0\r\n", "").2.contains(token.trim_matches(['<', '>'])));
    assert_eq!(d.ask("UNLOCK", "Dom/a.docx", &format!("Lock-Token: {token}\r\n"), "").0, 204);
    assert_eq!(other.ask("PUT", "Dom/a.docx", "", "teraz wolno").0, 204);

    // Hasło tylko do odczytu niczego nie zmieni.
    assert_eq!((ro.ask("GET", "Dom/b", "", "").2, ro.names("Dom").len()), ("x".into(), 2));
    for m in ["PUT", "DELETE", "MKCOL", "LOCK", "PROPPATCH", "UNLOCK"] {
        assert_eq!(ro.ask(m, "Dom/b", "", "").0, 403, "{m}");
    }
    assert_eq!((ro.to("MOVE", "Dom/b", "c", ""), ro.to("COPY", "Dom/b", "c", "")), (403, 403));

    // Limit miejsca i cudzy folder tylko do odczytu.
    let o = Dav::new(&ola, false);
    assert_eq!(o.ask("PUT", "a", "", &"x".repeat(700_000)).0, 201);
    assert_eq!((o.ask("PUT", "b", "", &"y".repeat(700_000)).0, o.to("COPY", "a", "b", "")), (507, 507));
    assert_eq!(o.names(""), ["a"]);
    assert_eq!(ala.post("/api/share", json!({ "paths": ["Dom"], "email": "ola@d.pl", "perms": 3 })).0, 200);
    assert_eq!(o.ask("GET", "Dom/b", "", "").2, "x");
    assert_eq!((o.ask("PUT", "Dom/b", "", "z").0, o.ask("PUT", "Dom/n", "", "z").0, o.ask("DELETE", "Dom/b", "", "").0, o.ask("DELETE", "Dom", "", "").0), (403, 403, 403, 403));
    assert_eq!((o.to("MOVE", "Dom/b", "b", ""), o.to("COPY", "Dom/b", "b", "")), (403, 201));
    assert_eq!(o.to("MOVE", "Dom", "Od Ali", ""), 201);
    assert_eq!((o.names("Od Ali").len(), d.names("Dom").len()), (2, 2), "zmiana miejsca u siebie nie rusza plików właściciela");
    assert_eq!(ala.post("/api/share", json!({ "paths": ["Dom"], "email": "ola@d.pl", "perms": 23 })).0, 200);
    assert_eq!(o.ask("PUT", "Od Ali/n", "", "od Oli").0, 201);
    assert_eq!(d.ask("GET", "Dom/n", "", "").2, "od Oli");
    assert_eq!(o.to("MOVE", "a", "Od Ali/a", ""), 201, "Ala nie ma limitu");
    assert_eq!(d.names("Dom"), ["a", "a.docx", "b", "n"]);

    // Usunięte hasło i zablokowane konto przestają działać od razu.
    let list = ola.get("/api/me").1["dav"].clone();
    assert!(list[0]["seen"].is_i64() && list[0]["read_only"] == false, "{list}");
    ola.post("/api/remove_dav", json!({ "id": list[0]["id"] }));
    assert_eq!(o.ask("GET", "a", "", "").0, 401);
    let id = ala.get("/api/me").1["dav"][0]["id"].clone();
    ola.post("/api/remove_dav", json!({ "id": id }));
    assert_eq!(ro.ask("GET", "Dom/b", "", "").0, 200, "cudzego hasła nie da się usunąć");
}

#[test]
fn searching() {
    let (_dir, ala, ola) = env();
    let d = Dav::new(&ala, false);
    d.ask("MKCOL", "Łąka", "", "");
    d.ask("PUT", "Łąka/Faktura 2025.md", "", "# Nic\nRachunek za PRĄD <b>");
    d.ask("PUT", "Łąka/obraz.png", "", "prąd");
    d.ask("PUT", "prad.txt", "", "coś innego");
    let find = |h: &Http, q: &str, more: &str| -> Vec<String> {
        h.get(&format!("/api/search?q={}{more}", enc(q))).1["items"].as_array().unwrap().iter().map(|x| x["path"].as_str().unwrap().into()).collect()
    };
    assert_eq!(find(&ala, "2025 fakt", ""), ["Łąka/Faktura 2025.md"]);
    assert_eq!(find(&ala, "laka", ""), ["Łąka"], "sama nazwa, a nie cała ścieżka");
    assert_eq!(find(&ala, "prąd", ""), ["prad.txt"]);
    assert_eq!(find(&ala, "za prad", "&inside=1"), ["Łąka/Faktura 2025.md"]);
    let v = ala.get(&format!("/api/search?q={}&inside=1", enc("prąd"))).1;
    assert_eq!((&v["items"][0]["line"], &v["items"][0]["hit"], &v["more"]), (&json!(2), &json!(["Rachunek za ", "PRĄD", " <b>"]), &json!(false)));
    assert_eq!(ala.get("/api/search?q=a").0, 400);
    assert!(find(&ola, "prąd", "").is_empty() && find(&ola, "prąd", "&inside=1").is_empty());
    assert_eq!(Http(ala.0, String::new()).get("/api/search?q=prad").0, 401);
}
