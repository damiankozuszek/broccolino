//! The WebDAV network drive and the search.
use broccolino::server::{Keep, Server};
use broccolino::util::to_hex;
use serde_json::{json, Value};
use std::net::SocketAddr;

mod common;
use common::Http;

const PASS: &str = "test password";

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
        self.ask(method, from, &format!("Destination: https://files.example.com/dav/{}\r\n{extra}", enc(to)), "").0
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

/// Ada has no space limit, and Eve has a million bytes.
fn env() -> (tempfile::TempDir, Http, Http) {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::bind(&dir.path().join("srv"), "127.0.0.1:0", Keep::default()).unwrap();
    let web = s.web("127.0.0.1:0").unwrap();
    let key = s.key();
    std::thread::spawn(move || s.run());
    let ada = enter(web, "/api/setup", json!({ "key": to_hex(&key), "email": "ada@example.com", "name": "ada", "password": PASS }));
    let r = ada.post("/api/admin/add_user", json!({ "email": "eve@example.com", "name": "eve", "quota": 1_000_000 })).1;
    let eve = enter(web, "/api/use_code", json!({ "code": r["code"], "password": PASS }));
    (dir, ada, eve)
}

#[test]
fn network_drive() {
    let (_dir, ada, _) = env();
    let d = Dav::new(&ada, false);
    // Without a password or with the panel cookie alone nobody gets in.
    let (code, head, _) = ada.raw("PROPFIND", "/dav/", "Depth: 0\r\n", "");
    assert!(code == 401 && head.contains("WWW-Authenticate: Basic"), "{head}");
    assert!(ada.raw("OPTIONS", "/", "", "").1.contains("DAV: 1, 2"));

    // Writing and reading.
    assert_eq!(d.ask("MKCOL", "Home", "", "").0, 201);
    assert_eq!(d.ask("MKCOL", "Home", "", "").0, 405);
    assert_eq!(d.ask("MKCOL", "missing/x", "", "").0, 409);
    assert_eq!(d.ask("PUT", "Home/ż & b.txt", "", "0123456789").0, 201);
    assert_eq!(d.ask("PUT", "missing/x", "", "x").0, 409);
    assert_eq!(d.ask("PUT", "Home", "", "x").0, 405);
    for bad in ["a:b", "CON", ".DS_Store", ".broccolino/x"] {
        assert!([400, 403].contains(&d.ask("PUT", bad, "", "x").0), "{bad}");
    }
    let (code, head, body) = d.ask("GET", "Home/ż & b.txt", "", "");
    assert!(code == 200 && body == "0123456789" && head.contains("octet-stream") && head.contains("attachment"));
    let tag = head.split("ETag: ").nth(1).unwrap().split("\r\n").next().unwrap().to_string();
    // Everything but the time of the answer, as a second may pass between them.
    let part = |path: &str| {
        let (code, head, body) = d.ask("GET", path, "Range: bytes=3-5\r\n", "");
        (code, head.lines().filter(|l| !l.starts_with("Date: ")).collect::<Vec<_>>().join("\n"), body)
    };
    let (code, _, body) = part("Home/ż & b.txt");
    assert_eq!((code, body.as_str()), (206, "345"));
    assert_eq!(part("home/Ż & B.TXT"), part("Home/ż & b.txt"));
    assert_eq!(d.ask("GET", "Home/ż & b.txt", "Range: bytes=10-\r\n", "").0, 416);
    assert_eq!(d.ask("GET", "Home/ż & b.txt", &format!("If-None-Match: {tag}\r\n"), "").0, 304);
    let (code, head, body) = d.ask("HEAD", "Home/ż & b.txt", "", "");
    assert!(code == 200 && head.contains("Content-Length: 10") && body.is_empty());
    assert_eq!(d.ask("PUT", "Home/ż & b.txt", "If-Match: \"other\"\r\n", "x").0, 412);
    assert_eq!(d.ask("PUT", "Home/ż & b.txt", &format!("If-Match: {tag}\r\n"), "new").0, 204);
    let v = ada.get(&format!("/api/versions?path={}", enc("Home/ż & b.txt"))).1;
    assert!(v["items"].as_array().unwrap().len() == 2 && v["items"][0]["device"] == "WebDAV · laptop", "{v}");
    assert_eq!(d.names("Home"), ["ż &amp; b.txt"]);
    assert_eq!(d.ask("PROPFIND", "", "", "").0, 403, "the whole tree at once");

    // A big file has many chunks; the range crosses their border.
    let big: String = (0..900_000).map(|i| format!("{i:06}")).collect();
    assert_eq!(d.ask("PUT", "big", "", &big).0, 201);
    assert_eq!(d.ask("GET", "big", "", "").2, big);
    for (a, b) in [(0, 0), (1_000_001, 4_800_003), (5_399_990, 5_399_999)] {
        assert_eq!(d.ask("GET", "big", &format!("Range: bytes={a}-{b}\r\n"), "").2, big[a..=b]);
    }
    // Content in pieces, without a given size, as Finder sends it.
    let part = Http(ada.0, String::new());
    let (code, ..) = {
        use std::io::{Read, Write};
        let mut s = std::net::TcpStream::connect(part.0).unwrap();
        write!(s, "PUT /dav/all-parts HTTP/1.1\r\nHost: x\r\nConnection: close\r\n{}Transfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n", d.1).unwrap();
        let mut b = String::new();
        s.read_to_string(&mut b).unwrap();
        (b[9..12].parse::<u16>().unwrap(), ())
    };
    assert_eq!((code, d.ask("GET", "all-parts", "", "").2), (201, "abcde".into()));

    // Moving, copying and replacing. The history follows the file, and a replaced file can be recovered.
    assert_eq!(d.to("MOVE", "Home", "Home/x", ""), 403);
    assert_eq!(d.to("MOVE", "Home", "Flat", ""), 201);
    assert_eq!(d.to("COPY", "Flat", "Copy", ""), 201);
    assert_eq!(d.to("COPY", "Flat", "Hollow", "Depth: 0\r\n"), 201);
    assert_eq!((d.names(""), d.names("Copy"), d.names("Hollow").len()), (["Copy", "Flat", "Hollow", "all-parts", "big"].map(String::from).to_vec(), vec!["ż &amp; b.txt".into()], 0));
    assert_eq!(d.to("MOVE", "all-parts", "Copy/ż & b.txt", "Overwrite: F\r\n"), 412);
    assert_eq!(d.to("MOVE", "all-parts", "Copy/ż & b.txt", ""), 204);
    let v = ada.get(&format!("/api/versions?path={}", enc("Copy/ż & b.txt"))).1;
    assert_eq!(v["items"].as_array().unwrap().len(), 3, "{v}");
    assert_eq!(ada.get("/api/trash").1["items"], json!([]), "saving through a temporary file does not litter the trash");
    assert_eq!(d.to("MOVE", "Copy", "KOPIA", ""), 201);
    assert_eq!(d.ask("DELETE", "KOPIA", "", "").0, 204);
    assert_eq!(d.ask("DELETE", "KOPIA", "", "").0, 404);
    assert_eq!(d.ask("DELETE", "", "", "").0, 403);
    assert_eq!(ada.get("/api/trash").1["items"].as_array().unwrap().len(), 2, "the deleted file and the one replaced earlier");

    // Windows sets the dates after writing.
    let (code, _, b) = d.ask("PROPPATCH", "big", "", "<D:propertyupdate xmlns:D=\"DAV:\" xmlns:Z=\"urn:schemas-microsoft-com:\"><D:set><D:prop><Z:Win32LastModifiedTime>x</Z:Win32LastModifiedTime></D:prop></D:set></D:propertyupdate>");
    assert!(code == 207 && b.contains("200 OK"), "{b}");
}

#[test]
fn locks_rights_and_quota() {
    let (_dir, ada, eve) = env();
    let (d, other, ro) = (Dav::new(&ada, false), Dav::new(&ada, false), Dav::new(&ada, true));
    d.ask("MKCOL", "Home", "", "");
    let info = "<D:lockinfo xmlns:D=\"DAV:\"/>";
    let (code, head, _) = d.ask("LOCK", "Home/a.docx", "Timeout: Second-600\r\n", info);
    assert_eq!(code, 201);
    let token = head.split("Lock-Token: ").nth(1).unwrap().split("\r\n").next().unwrap().to_string();
    let mine = format!("If: ({token})\r\n");
    assert_eq!(d.ask("PUT", "Home/a.docx", &mine, "mine").0, 204);
    assert_eq!(other.ask("PUT", "Home/A.docx", "", "foreign").0, 423);
    assert_eq!((other.ask("DELETE", "Home", "", "").0, other.to("MOVE", "Home", "X", ""), other.ask("LOCK", "Home/a.docx", "", info).0), (423, 423, 423));
    assert_eq!(other.ask("PUT", "Home/b", "", "x").0, 201);
    assert_eq!(d.ask("LOCK", "Home/a.docx", &mine, "").0, 200);
    assert!(d.ask("PROPFIND", "Home/a.docx", "Depth: 0\r\n", "").2.contains(token.trim_matches(['<', '>'])));
    assert_eq!(d.ask("UNLOCK", "Home/a.docx", &format!("Lock-Token: {token}\r\n"), "").0, 204);
    assert_eq!(other.ask("PUT", "Home/a.docx", "", "allowed now").0, 204);

    // A read-only password changes nothing.
    assert_eq!((ro.ask("GET", "Home/b", "", "").2, ro.names("Home").len()), ("x".into(), 2));
    for m in ["PUT", "DELETE", "MKCOL", "LOCK", "PROPPATCH", "UNLOCK"] {
        assert_eq!(ro.ask(m, "Home/b", "", "").0, 403, "{m}");
    }
    assert_eq!((ro.to("MOVE", "Home/b", "c", ""), ro.to("COPY", "Home/b", "c", "")), (403, 403));

    // The space limit and a read-only folder of another person.
    let o = Dav::new(&eve, false);
    assert_eq!(o.ask("PUT", "a", "", &"x".repeat(700_000)).0, 201);
    assert_eq!((o.ask("PUT", "b", "", &"y".repeat(700_000)).0, o.to("COPY", "a", "b", "")), (507, 507));
    assert_eq!(o.names(""), ["a"]);
    assert_eq!(ada.post("/api/share", json!({ "paths": ["Home"], "email": "eve@example.com", "perms": 3 })).0, 200);
    assert_eq!(o.ask("GET", "Home/b", "", "").2, "x");
    assert_eq!((o.ask("PUT", "Home/b", "", "z").0, o.ask("PUT", "Home/n", "", "z").0, o.ask("DELETE", "Home/b", "", "").0, o.ask("DELETE", "Home", "", "").0), (403, 403, 403, 403));
    assert_eq!((o.to("MOVE", "Home/b", "b", ""), o.to("COPY", "Home/b", "b", "")), (403, 201));
    assert_eq!(o.to("MOVE", "Home", "From Ada", ""), 201);
    assert_eq!((o.names("From Ada").len(), d.names("Home").len()), (2, 2), "a move on one's own side does not touch the owner's files");
    assert_eq!(ada.post("/api/share", json!({ "paths": ["Home"], "email": "eve@example.com", "perms": 23 })).0, 200);
    assert_eq!(o.ask("PUT", "From Ada/n", "", "by Eve").0, 201);
    assert_eq!(d.ask("GET", "Home/n", "", "").2, "by Eve");
    assert_eq!(o.to("MOVE", "a", "From Ada/a", ""), 201, "Ada has no limit");
    assert_eq!(d.names("Home"), ["a", "a.docx", "b", "n"]);

    // A removed password and a blocked account stop working at once.
    let list = eve.get("/api/me").1["dav"].clone();
    assert!(list[0]["seen"].is_i64() && list[0]["read_only"] == false, "{list}");
    eve.post("/api/remove_dav", json!({ "id": list[0]["id"] }));
    assert_eq!(o.ask("GET", "a", "", "").0, 401);
    let id = ada.get("/api/me").1["dav"][0]["id"].clone();
    eve.post("/api/remove_dav", json!({ "id": id }));
    assert_eq!(ro.ask("GET", "Home/b", "", "").0, 200, "a password of another person cannot be removed");
}

/// The password of the account works too, and a drive that still has the old one harms nothing.
#[test]
fn drive_with_the_account_password() {
    let (_dir, ada, eve) = env();
    let with = |email: &str, pass: &str| Dav(Http(ada.0, String::new()), format!("Authorization: Basic {}\r\n", base64(&format!("{email}:{pass}"))));
    let code = |d: &Dav| d.ask("PROPFIND", "", "Depth: 0\r\n", "").0;
    let d = with("EVE@example.com", PASS);
    // Many requests at once, as programs send them, with the password not checked yet.
    std::thread::scope(|s| {
        let all: Vec<_> = (0..16).map(|_| s.spawn(|| code(&d))).collect();
        assert!(all.into_iter().all(|t| t.join().unwrap() == 207));
    });
    assert_eq!((d.ask("PUT", "a", "", "abc").0, d.ask("GET", "a", "", "").2.as_str()), (201, "abc"));
    assert!(Dav::new(&ada, false).names("").is_empty(), "everyone has their own files");
    let t = std::time::Instant::now();
    assert!((0..50).all(|_| code(&d) == 207) && t.elapsed().as_millis() < 2000, "the hash is computed once: {:?}", t.elapsed());

    // An old password repeated by a program counts as one attempt.
    assert_eq!(eve.post("/api/password", json!({ "old": PASS, "password": "another password" })).0, 200);
    assert!((0..12).all(|_| code(&d) == 401));
    let new = with("eve@example.com", "another password");
    assert_eq!(code(&new), 207);
    // Guessing is stopped, but whoever is already connected keeps working, and so does signing in to the panel.
    std::thread::scope(|s| (0..5).for_each(|k| drop(s.spawn(move || (0..2).for_each(|i| assert_eq!(code(&with("ada@example.com", &format!("guess {k} {i}"))), 401))))));
    assert_eq!((code(&with("ada@example.com", PASS)), code(&with("nobody@example.com", PASS)), code(&with("eve@example.com", ""))), (429, 401, 401));
    assert_eq!((code(&new), code(&Dav::new(&ada, true))), (207, 207));
    enter(ada.0, "/api/login", json!({ "email": "ada@example.com", "password": PASS }));

    let id = ada.get("/api/admin/users").1["users"].as_array().unwrap().iter().find(|u| u["email"] == "eve@example.com").unwrap()["id"].clone();
    assert_eq!(ada.post("/api/admin/edit_user", json!({ "id": id, "email": "eve@example.com", "name": "eve", "blocked": true })).0, 200);
    assert_eq!(code(&new), 401, "a blocked account");
}

#[test]
fn searching() {
    let (_dir, ada, eve) = env();
    let d = Dav::new(&ada, false);
    d.ask("MKCOL", "Łódź", "", "");
    d.ask("PUT", "Łódź/Invoice 2025.md", "", "# Nothing\nThe bill for CAFÉ <b>");
    d.ask("PUT", "Łódź/image.png", "", "café");
    d.ask("PUT", "cafe.txt", "", "something else");
    let find = |h: &Http, q: &str, more: &str| -> Vec<String> {
        h.get(&format!("/api/search?q={}{more}", enc(q))).1["items"].as_array().unwrap().iter().map(|x| x["path"].as_str().unwrap().into()).collect()
    };
    assert_eq!(find(&ada, "2025 inv", ""), ["Łódź/Invoice 2025.md"]);
    assert_eq!(find(&ada, "lodz", ""), ["Łódź"], "only the name, not the whole path");
    assert_eq!(find(&ada, "café", ""), ["cafe.txt"]);
    assert_eq!(find(&ada, "for cafe", "&inside=1"), ["Łódź/Invoice 2025.md"]);
    let v = ada.get(&format!("/api/search?q={}&inside=1", enc("café"))).1;
    assert_eq!((&v["items"][0]["line"], &v["items"][0]["hit"], &v["more"]), (&json!(2), &json!(["The bill for ", "CAFÉ", " <b>"]), &json!(false)));
    assert_eq!(ada.get("/api/search?q=a").0, 400);
    assert!(find(&eve, "café", "").is_empty() && find(&eve, "café", "&inside=1").is_empty());
    assert_eq!(Http(ada.0, String::new()).get("/api/search?q=cafe").0, 401);
}
