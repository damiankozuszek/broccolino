//! Wysyłanie dużych plików w częściach i postęp pobierania w panelu.
use broccolino::server::{Keep, Server};
use broccolino::util::to_hex;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};

mod common;
use common::Http;

const PASS: &str = "testowe hasło";
const PART: usize = 4 << 20;

fn enter(web: SocketAddr, path: &str, body: Value) -> Http {
    let (code, v, head) = Http(web, String::new()).post(path, body);
    assert_eq!(code, 200, "{path} {v}");
    Http(web, head.split("Set-Cookie: ").nth(1).unwrap().split(';').next().unwrap().into())
}

/// Ala bez limitu i Ola z limitem 12 MB.
fn env() -> (tempfile::TempDir, Http, Http) {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::bind(&dir.path().join("srv"), "127.0.0.1:0", Keep::default()).unwrap();
    let (web, key) = (s.web("127.0.0.1:0").unwrap(), s.key());
    std::thread::spawn(move || s.run());
    let ala = enter(web, "/api/setup", json!({ "key": to_hex(&key), "email": "ala@d.pl", "name": "Ala", "password": PASS }));
    let r = ala.post("/api/admin/add_user", json!({ "email": "ola@d.pl", "name": "Ola", "quota": 12_000_000 })).1;
    let ola = enter(web, "/api/use_code", json!({ "code": r["code"], "password": PASS }));
    (dir, ala, ola)
}

/// Treść, w której żadne dwie części nie są takie same.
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
    let (_d, ala, ola) = env();
    let data = text(5 * PART + 12345);
    let p: Vec<&str> = (0..6).map(|i| &data[i * PART..data.len().min((i + 1) * PART)]).collect();
    let id = start(&ala, "film.mkv", data.len());
    assert_eq!(part(&ola, &id, 0, p[0]).0, 410, "cudze wysyłanie");
    assert_eq!(ala.raw("PUT", &format!("/api/part?id={id}&n=0"), "", p[0]).0, 403, "żądanie obcej strony");
    for n in [2, 0, 0, 1, 2, 5] {
        assert_eq!(part(&ala, &id, n, p[n]).0, 200, "część {n}");
    }
    assert_eq!(part(&ala, &id, 3, "za krótka").0, 400);
    assert_eq!(part(&ala, &id, 6, "za daleko").0, 400);
    assert_eq!(ala.post("/api/upload_done", json!({ "id": id })).0, 409, "brakuje części");

    // Połączenie zerwane w połowie części: ta sama część idzie jeszcze raz.
    let mut s = TcpStream::connect(ala.0).unwrap();
    write!(s, "PUT /api/part?id={id}&n=3 HTTP/1.1\r\nHost: x\r\nCookie: {}\r\nX-Broccolino: 1\r\nContent-Length: {PART}\r\n\r\n{}", ala.1, &p[3][..PART / 2]).unwrap();
    drop(s);
    for n in [3, 4] {
        assert_eq!(part(&ala, &id, n, p[n]).0, 200, "część {n}");
    }
    let (code, v, _) = ala.post("/api/upload_done", json!({ "id": id }));
    assert_eq!((code, v["path"].as_str()), (200, Some("film.mkv")), "{v}");
    // Odpowiedź mogła zginąć, więc drugie takie żądanie daje ten sam wynik, a nie drugi plik.
    assert_eq!(ala.post("/api/upload_done", json!({ "id": id })).1, v);
    let list = ala.get("/api/list?path=").1;
    assert_eq!((list.as_array().unwrap().len(), &list[0]["size"], &list[0]["time"]), (1, &json!(data.len()), &json!(1_700_000_000)));
    assert!(ala.raw("GET", "/api/download?path=film.mkv", "", "").2 == data.as_bytes(), "treść");

    // Zajęta nazwa dostaje numer.
    let id = start(&ala, "film.mkv", PART + 1);
    assert_eq!((part(&ala, &id, 0, p[0]).0, part(&ala, &id, 1, "x").0), (200, 200));
    assert_eq!(ala.post("/api/upload_done", json!({ "id": id })).1["path"], "film (2).mkv");
}

#[test]
fn limits_cancel_and_small_files_sent_twice() {
    let (_d, ala, ola) = env();
    let over = ola.post("/api/upload", json!({ "path": "a.bin", "size": 13_000_000 }));
    assert_eq!(over.0, 413, "{}", over.1);
    let id = start(&ola, "a.bin", 9_000_000);
    assert_eq!(ola.post("/api/upload", json!({ "path": "b.bin", "size": 9_000_000 })).0, 413, "miejsce zajęte przez plik w drodze");
    assert_eq!(part(&ola, &id, 0, &text(PART)).0, 200);
    assert_eq!(ola.post("/api/upload_cancel", json!({ "id": id })).0, 200);
    assert_eq!((part(&ola, &id, 1, &text(PART)).0, ola.post("/api/upload_done", json!({ "id": id })).0), (410, 410));
    assert_eq!(ola.get("/api/list?path=").1, json!([]));
    start(&ola, "b.bin", 9_000_000);

    // Za daleko naprzód: serwer nie zbiera w pamięci całego pliku.
    let id = start(&ala, "duzy.bin", 100 * PART);
    let far = part(&ala, &id, 8, &text(PART));
    assert_eq!(far.0, 429, "{}", far.1);

    let small = |n: &str| ala.raw("PUT", &format!("/api/put?path=m.txt&once={n}"), "X-Broccolino: 1\r\n", "mały").2;
    assert_eq!(small("1"), small("1"));
    assert_ne!(small("1"), small("2"));
    assert_eq!(ala.get("/api/list?path=").1.as_array().unwrap().len(), 2);
}

#[test]
fn download_progress_and_stop() {
    let (_d, ala, _) = env();
    let data = text(3 * PART);
    let id = start(&ala, "f.bin", data.len());
    for n in 0..3 {
        assert_eq!(part(&ala, &id, n, &data[n * PART..(n + 1) * PART]).0, 200);
    }
    assert_eq!(ala.post("/api/upload_done", json!({ "id": id })).0, 200);

    let (a, b) = ("a".repeat(32), "b".repeat(32));
    assert!(ala.raw("GET", &format!("/api/download?path=f.bin&track={a}"), "", "").2 == data.as_bytes());
    let v = ala.get(&format!("/api/tracks?ids={a},{b}")).1;
    assert_eq!(v, json!({ &a: { "sent": data.len(), "size": data.len(), "ended": true } }));

    // Anulowane w trakcie urywa się, a ponowione przez przeglądarkę nie rusza.
    let mut s = TcpStream::connect(ala.0).unwrap();
    write!(s, "GET /api/download?path=f.bin&track={b} HTTP/1.1\r\nHost: x\r\nCookie: {}\r\n\r\n", ala.1).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
    s.read_exact(&mut [0; 1000]).unwrap();
    assert_eq!(ala.post("/api/track_stop", json!({ "id": b })).0, 200);
    let mut rest = Vec::new();
    let end = s.read_to_end(&mut rest);
    let open = end.is_err_and(|e| matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock));
    assert!(!open, "połączenie wisi otwarte");
    assert!(rest.len() < data.len(), "pobieranie nie zostało przerwane");
    assert_eq!(ala.raw("GET", &format!("/api/download?path=f.bin&track={b}"), "", "").0, 410);
}
