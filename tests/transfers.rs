//! Uploading big files in parts and the progress of downloads in the panel.
use broccolino::server::{Keep, Server};
use broccolino::util::to_hex;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};

mod common;
use common::Http;

const PASS: &str = "test password";
const PART: usize = 4 << 20;

fn enter(web: SocketAddr, path: &str, body: Value) -> Http {
    let (code, v, head) = Http(web, String::new()).post(path, body);
    assert_eq!(code, 200, "{path} {v}");
    Http(web, head.split("Set-Cookie: ").nth(1).unwrap().split(';').next().unwrap().into())
}

/// Ada without a limit and Eve with a limit of 12 MB.
fn env() -> (tempfile::TempDir, Http, Http) {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::bind(&dir.path().join("srv"), "127.0.0.1:0", Keep::default()).unwrap();
    let (web, key) = (s.web("127.0.0.1:0").unwrap(), s.key());
    std::thread::spawn(move || s.run());
    let ada = enter(web, "/api/setup", json!({ "key": to_hex(&key), "email": "ada@example.com", "name": "Ada", "password": PASS }));
    let r = ada.post("/api/admin/add_user", json!({ "email": "eve@example.com", "name": "Eve", "quota": 12_000_000 })).1;
    let eve = enter(web, "/api/use_code", json!({ "code": r["code"], "password": PASS }));
    (dir, ada, eve)
}

/// Content in which no two parts are the same.
fn text(n: usize) -> String {
    let mut x = 7u64;
    let mut s = String::with_capacity(n + 16);
    while s.len() < n {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        s += &format!("{x:016x}");
    }
    s.truncate(n);
    s
}

fn part(h: &Http, id: &str, n: usize, body: &str) -> (u16, String) {
    let (code, _, b) = h.raw("PUT", &format!("/api/part?id={id}&n={n}"), "X-Broccolino: 1\r\n", body);
    (code, String::from_utf8(b).unwrap())
}

fn start(h: &Http, path: &str, size: usize) -> String {
    let (code, v, _) = h.post("/api/upload", json!({ "path": path, "size": size, "time": 1_700_000_000 }));
    assert_eq!((code, v["part"].as_u64()), (200, Some(PART as u64)), "{v}");
    v["id"].as_str().unwrap().into()
}

#[test]
fn parts_in_any_order_and_repeated() {
    let (_d, ada, eve) = env();
    let data = text(5 * PART + 12345);
    let p: Vec<&str> = (0..6).map(|i| &data[i * PART..data.len().min((i + 1) * PART)]).collect();
    let id = start(&ada, "film.mkv", data.len());
    assert_eq!(part(&eve, &id, 0, p[0]).0, 410, "an upload of another person");
    assert_eq!(ada.raw("PUT", &format!("/api/part?id={id}&n=0"), "", p[0]).0, 403, "a request of a foreign page");
    for n in [2, 0, 0, 1, 2, 5] {
        assert_eq!(part(&ada, &id, n, p[n]).0, 200, "part {n}");
    }
    assert_eq!(part(&ada, &id, 3, "too short").0, 400);
    assert_eq!(part(&ada, &id, 6, "too far").0, 400);
    assert_eq!(ada.post("/api/upload_done", json!({ "id": id })).0, 409, "parts are missing");

    // A connection broken halfway through a part: the same part goes once more.
    let mut s = TcpStream::connect(ada.0).unwrap();
    write!(s, "PUT /api/part?id={id}&n=3 HTTP/1.1\r\nHost: x\r\nCookie: {}\r\nX-Broccolino: 1\r\nContent-Length: {PART}\r\n\r\n{}", ada.1, &p[3][..PART / 2]).unwrap();
    drop(s);
    for n in [3, 4] {
        assert_eq!(part(&ada, &id, n, p[n]).0, 200, "part {n}");
    }
    let (code, v, _) = ada.post("/api/upload_done", json!({ "id": id }));
    assert_eq!((code, v["path"].as_str()), (200, Some("film.mkv")), "{v}");
    // The answer could have been lost, so a second such request gives the same result, not a second file.
    assert_eq!(ada.post("/api/upload_done", json!({ "id": id })).1, v);
    let list = ada.get("/api/list?path=").1;
    assert_eq!((list.as_array().unwrap().len(), &list[0]["size"], &list[0]["time"]), (1, &json!(data.len()), &json!(1_700_000_000)));
    assert!(ada.raw("GET", "/api/download?path=film.mkv", "", "").2 == data.as_bytes(), "content");

    // A taken name gets a number.
    let id = start(&ada, "film.mkv", PART + 1);
    assert_eq!((part(&ada, &id, 0, p[0]).0, part(&ada, &id, 1, "x").0), (200, 200));
    assert_eq!(ada.post("/api/upload_done", json!({ "id": id })).1["path"], "film (2).mkv");
}

#[test]
fn limits_cancel_and_small_files_sent_twice() {
    let (_d, ada, eve) = env();
    let over = eve.post("/api/upload", json!({ "path": "a.bin", "size": 13_000_000 }));
    assert_eq!(over.0, 413, "{}", over.1);
    let id = start(&eve, "a.bin", 9_000_000);
    assert_eq!(eve.post("/api/upload", json!({ "path": "b.bin", "size": 9_000_000 })).0, 413, "space taken by a file on its way");
    assert_eq!(part(&eve, &id, 0, &text(PART)).0, 200);
    assert_eq!(eve.post("/api/upload_cancel", json!({ "id": id })).0, 200);
    assert_eq!((part(&eve, &id, 1, &text(PART)).0, eve.post("/api/upload_done", json!({ "id": id })).0), (410, 410));
    assert_eq!(eve.get("/api/list?path=").1, json!([]));
    start(&eve, "b.bin", 9_000_000);

    // Too far ahead: the server does not collect the whole file in memory.
    let id = start(&ada, "big.bin", 100 * PART);
    let far = part(&ada, &id, 8, &text(PART));
    assert_eq!(far.0, 429, "{}", far.1);

    let small = |n: &str| ada.raw("PUT", &format!("/api/put?path=m.txt&once={n}"), "X-Broccolino: 1\r\n", "small").2;
    assert_eq!(small("1"), small("1"));
    assert_ne!(small("1"), small("2"));
    assert_eq!(ada.get("/api/list?path=").1.as_array().unwrap().len(), 2);
}

#[test]
fn download_progress_and_stop() {
    let (_d, ada, _) = env();
    let data = text(3 * PART);
    let id = start(&ada, "f.bin", data.len());
    for n in 0..3 {
        assert_eq!(part(&ada, &id, n, &data[n * PART..(n + 1) * PART]).0, 200);
    }
    assert_eq!(ada.post("/api/upload_done", json!({ "id": id })).0, 200);

    let (a, b) = ("a".repeat(32), "b".repeat(32));
    assert!(ada.raw("GET", &format!("/api/download?path=f.bin&track={a}"), "", "").2 == data.as_bytes());
    let v = ada.get(&format!("/api/tracks?ids={a},{b}")).1;
    assert_eq!(v, json!({ &a: { "sent": data.len(), "size": data.len(), "ended": true } }));

    // A cancelled one breaks off halfway, and it does not start when the browser tries again.
    let mut s = TcpStream::connect(ada.0).unwrap();
    write!(s, "GET /api/download?path=f.bin&track={b} HTTP/1.1\r\nHost: x\r\nCookie: {}\r\n\r\n", ada.1).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
    s.read_exact(&mut [0; 1000]).unwrap();
    assert_eq!(ada.post("/api/track_stop", json!({ "id": b })).0, 200);
    let mut rest = Vec::new();
    let end = s.read_to_end(&mut rest);
    let open = end.is_err_and(|e| matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock));
    assert!(!open, "the connection hangs open");
    assert!(rest.len() < data.len(), "the download was not broken off");
    assert_eq!(ada.raw("GET", &format!("/api/download?path=f.bin&track={b}"), "", "").0, 410);
}
