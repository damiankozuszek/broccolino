//! Moving, copying and renaming in the panel, and the windows opened by the program.
use broccolino::client::api::{encode, Api};
use broccolino::client::{init, login, remote::Remote, Client, Config};
use broccolino::server::{Keep, Server};
use broccolino::util::to_hex;
use serde_json::{json, Value};
use std::fs;
use std::net::SocketAddr;

mod common;
use common::Http;

const PASS: &str = "test password";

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
    ada: Http,
    /// Has a limit of a million bytes.
    eve: Http,
}

fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::bind(&dir.path().join("srv"), "127.0.0.1:0", Keep::default()).unwrap();
    let (addr, web, key) = (s.addr(), s.web("127.0.0.1:0").unwrap(), s.key());
    std::thread::spawn(move || s.run());
    let ada = enter(web, "/api/setup", json!({ "key": to_hex(&key), "email": "ada@example.com", "name": "Ada", "password": PASS }));
    let r = ada.post("/api/admin/add_user", json!({ "email": "eve@example.com", "name": "Eve", "quota": 1_000_000 })).1;
    let eve = enter(web, "/api/use_code", json!({ "code": r["code"], "password": PASS }));
    Env { dir, addr, web, ada, eve }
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
    let ada = &e.ada;
    for d in ["Home", "Home/Photos", "Work"] {
        assert_eq!(ada.post("/api/mkdir", json!({ "path": d })).0, 200);
    }
    put(ada, "Home/a.txt", "once");
    put(ada, "Home/Photos/cat.png", "cat");
    put(ada, "Work/A.txt", "other");
    let paste = |h: &Http, paths: &[&str], to: &str, copy: bool| h.post("/api/paste", json!({ "paths": paths, "to": to, "copy": copy }));

    // Moving onto a taken name does not replace the file, and the history follows it.
    let r = paste(ada, &["Home/a.txt"], "Work", false);
    assert_eq!((r.0, &r.1["items"]), (200, &json!([["Home/a.txt", "Work/a (2).txt"]])));
    let v = ada.get(&format!("/api/versions?path={}", enc("Work/a (2).txt"))).1;
    assert_eq!(v["items"].as_array().unwrap().len(), 2, "{v}");
    assert_eq!(ada.get("/api/trash").1["items"], json!([]));

    // A folder with its content; what was also selected inside it goes with it only once.
    let r = paste(ada, &["Home/Photos", "Home/Photos/cat.png"], "Work", true);
    assert_eq!(r.1["items"], json!([["Home/Photos", "Work/Photos"]]));
    assert_eq!((names(ada, "Work/Photos", ""), names(ada, "Home/Photos", "")), (vec!["cat.png".to_string()], vec!["cat.png".to_string()]));
    // A copy in the same place, a move to the same place and to the main folder.
    assert_eq!(paste(ada, &["Work/Photos/cat.png"], "Work/Photos", true).1["items"][0][1], "Work/Photos/cat (2).png");
    assert_eq!(paste(ada, &["Work/Photos/cat.png"], "Work/Photos", false).1["items"], json!([]));
    assert_eq!(paste(ada, &["Work/Photos/cat.png", "Home/Photos/cat.png"], "", false).0, 200);
    assert_eq!(names(ada, "", ""), ["Home", "Work", "cat (2).png", "cat.png"]);
    for (paths, to, code) in [(["Home"], "Home/Photos", 400), (["Home"], "Home", 400), (["missing"], "Home", 404), ([""], "Home", 400), (["Home"], "missing", 404), (["Home/../x"], "", 404)] {
        assert_eq!(paste(ada, &paths, to, false).0, code, "{paths:?} → {to}");
        assert_eq!(paste(ada, &paths, to, true).0, code, "{paths:?} → {to}");
    }

    let rename = |h: &Http, path: &str, name: &str, link: &str| h.post("/api/rename", json!({ "path": path, "name": name, "link": link }));
    assert_eq!(rename(ada, "Work/Photos", "photos", "").1["items"], json!([["Work/Photos", "Work/photos"]]));
    assert_eq!(names(ada, "Work/photos", ""), ["cat (2).png"]);
    assert_eq!(rename(ada, "cat.png", "CAT (2).png", "").0, 409);
    for bad in ["", "a/b", "CON", "a:b", "..", ".broccolino"] {
        assert_eq!(rename(ada, "cat.png", bad, "").0, 400, "{bad}");
    }

    // A folder of another person: without the right to edit it can only be copied, or moved as a whole on one's own side.
    let share = |perms: i64| assert_eq!(ada.post("/api/share", json!({ "paths": ["Work"], "email": "eve@example.com", "perms": perms })).0, 200);
    share(3);
    assert_eq!((paste(&e.eve, &["Work/A.txt"], "", false).0, rename(&e.eve, "Work/A.txt", "b", "").0, paste(&e.eve, &["Work/A.txt"], "Work", true).0), (403, 403, 403));
    assert_eq!((paste(&e.eve, &["Work/A.txt"], "", true).0, rename(&e.eve, "Work", "From Ada", "").0), (200, 200));
    assert_eq!((names(&e.eve, "", ""), names(ada, "Work", "").len()), (vec!["A.txt".to_string(), "From Ada".into()], 3));
    // The limit is that of the person who gets the file.
    put(ada, "Work/big", &"x".repeat(1_100_000));
    assert_eq!(paste(&e.eve, &["From Ada/big"], "", true).0, 507);
    assert_eq!(names(&e.eve, "", "").len(), 2);

    // A link: tidying up in the folder needs the right to edit, and above it is never possible.
    let link = |paths: &[&str], perms: i64| ada.post("/api/link", json!({ "paths": paths, "perms": perms })).1["token"].as_str().unwrap().to_string();
    let anon = Http(e.web, String::new());
    let (look, edit, list) = (link(&["Home"], 3), link(&["Home"], 23), link(&["Home", "cat.png"], 23));
    assert_eq!(rename(&anon, "Photos", "x", &look).0, 403);
    assert_eq!(rename(&anon, "Photos", "Pics", &edit).0, 200);
    assert_eq!(anon.post("/api/paste", json!({ "paths": ["Pics"], "to": "", "copy": true, "link": edit })).1["items"], json!([["Pics", "Pics (2)"]]));
    assert_eq!(names(ada, "Home", ""), ["Pics", "Pics (2)"]);
    assert_eq!((rename(&anon, "cat.png", "x.png", &list).0, rename(&anon, "Home", "x", &list).0, rename(&anon, "", "x", &edit).0), (400, 400, 400));
    assert_eq!(anon.post("/api/paste", json!({ "paths": ["Home/Pics"], "to": "", "copy": false, "link": list })).0, 404);
}

#[test]
fn program_windows() {
    let e = env();
    let (server, root) = (e.addr.to_string(), e.dir.path().join("a"));
    e.ada.post("/api/mkdir", json!({ "path": "Home" }));
    let key = login(&server, "ada@example.com", PASS, "laptop").unwrap();
    init(&root, &Config { server: server.clone(), remote: "/Home".into(), device: "laptop".into(), key }).unwrap();
    fs::write(root.join("ż b.txt"), "x").unwrap();
    Client::open(&root).unwrap().sync().unwrap();

    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        assert!(fs::metadata(root.join(".broccolino")).unwrap().file_attributes() & 2 != 0, "the folder of the program has to be hidden");
    }

    let me = Remote::open(&root).unwrap().account().unwrap();
    assert_eq!((me.name.as_str(), me.email.as_str(), me.avatar.len(), me.used, me.limit), ("Ada", "ada@example.com", 24, 1, None));

    let w = Remote::open(&root).unwrap().window().unwrap();
    assert_eq!(w.web, format!("http://{}", e.web));
    // The windows for sharing and versions use the same commands.
    let api = Api::open(&root).unwrap();
    let path = api.path("ż b.txt");
    assert_eq!(path, "Home/ż b.txt");
    let l = api.post("link", &json!({ "paths": [path], "perms": 3, "until": null })).unwrap();
    assert!(api.link(l["token"].as_str().unwrap()).starts_with(&format!("{}/s/", w.web)));
    assert_eq!(api.get("links").unwrap()[0]["items"][0]["path"], "Home/ż b.txt");
    let v = api.get(&format!("versions?path={}", encode(&path))).unwrap();
    let to = e.dir.path().join("version.txt");
    api.save(&path, v["items"][0]["rev"].as_u64(), &to).unwrap();
    assert_eq!(fs::metadata(&to).unwrap().len(), v["items"][0]["size"].as_u64().unwrap());
    let err = api.get("versions?path=../x").and_then(|_| api.post("admin/users", &json!({}))).unwrap_err().to_string();
    assert!(!err.is_empty() && api.save("Home/not here", None, &e.dir.path().join("x")).is_err() && !e.dir.path().join("x").exists());

    // The code works once and gives access to the files, but not to the account or administration.
    let anon = Http(e.web, String::new());
    let (code, _, head) = anon.post("/api/window", json!({ "code": w.code }));
    assert_eq!((code, anon.post("/api/window", json!({ "code": w.code })).0, anon.post("/api/window", json!({})).0), (200, 410, 410));
    let win = Http(e.web, cookie(&head));
    let state = win.get("/api/state").1;
    assert!(state["window"] == true && state["user"]["name"] == "Ada" && e.ada.get("/api/state").1["window"] == false);
    assert_eq!((names(&win, "Home", ""), win.get("/api/shares").0, win.get("/api/trash").0), (vec!["ż b.txt".to_string()], 200, 200));
    assert_eq!(win.get("/api/admin/users").0, 403);
    for p in ["admin/add_user", "admin/mail", "password", "add_dav", "remove_dav", "remove_device"] {
        assert_eq!(win.post(&format!("/api/{p}"), json!({ "old": PASS, "password": "new password 123", "name": "x" })).0, 403, "{p}");
    }
    // A disconnected device loses its windows too.
    let id = e.ada.get("/api/me").1["devices"][0]["id"].clone();
    assert_eq!(e.ada.post("/api/remove_device", json!({ "id": id })).0, 200);
    assert_eq!((win.get("/api/shares").0, win.get("/api/state").1["user"].clone()), (401, Value::Null));
}
