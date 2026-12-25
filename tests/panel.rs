use broccolino::client::{init, Client, Config};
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
    init(&root, &Config { server, remote: "Dom".into(), device: "a".into(), key }).unwrap();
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
    assert_eq!(h.post("/api/login", json!({ "password": "" })).0, 403);
    assert_eq!(h.post("/api/setup", json!({ "key": "0".repeat(64), "password": "testowe hasło" })).0, 403);
    assert_eq!(h.post("/api/setup", json!({ "key": to_hex(&key), "password": "krótkie" })).0, 400);
    let (code, _, head) = h.post("/api/setup", json!({ "key": to_hex(&key), "password": "testowe hasło" }));
    assert!(code == 200 && head.contains("HttpOnly; SameSite=Strict"));
    let old = head.split("Set-Cookie: ").nth(1).unwrap().split(';').next().unwrap().to_string();
    assert_eq!(h.post("/api/login", json!({ "password": "testowe hasło!" })).0, 403);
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
