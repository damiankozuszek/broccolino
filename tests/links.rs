//! Links, permissions, files saved in the panel, and the program connecting through the panel port.
use broccolino::client::{init, login, Client, Config};
use broccolino::server::{Keep, Server};
use broccolino::util::to_hex;
use serde_json::{json, Value};
use std::fs;
use std::net::SocketAddr;

mod common;
use common::Http;

const PASS: &str = "test password";
const VIEW: i64 = 1;
const DOWNLOAD: i64 = 2;
const EDIT: i64 = 4;
const SHARE: i64 = 8;
const UPLOAD: i64 = 16;

struct Env {
    _dir: tempfile::TempDir,
    web: SocketAddr,
    ada: Http,
    eve: Http,
    ian: Http,
    a: Client,
    root: std::path::PathBuf,
}

fn enter(web: SocketAddr, path: &str, body: Value) -> Http {
    let (code, v, head) = Http(web, String::new()).post(path, body);
    assert_eq!(code, 200, "{path} {v}");
    Http(web, head.split("Set-Cookie: ").nth(1).unwrap().split(';').next().unwrap().into())
}

/// Ada has files on a computer connected through the panel port; Eve and Ian have empty accounts.
fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::bind(&dir.path().join("srv"), "127.0.0.1:0", Keep::default()).unwrap();
    let web = s.web("127.0.0.1:0").unwrap();
    let key = s.key();
    std::thread::spawn(move || s.run());
    let ada = enter(web, "/api/setup", json!({ "key": to_hex(&key), "email": "ada@example.com", "name": "ada", "password": PASS }));
    let add = |n: &str, quota: Value| {
        let r = ada.post("/api/admin/add_user", json!({ "email": format!("{n}@example.com"), "name": n, "quota": quota })).1;
        enter(web, "/api/use_code", json!({ "code": r["code"], "password": PASS }))
    };
    let (eve, ian) = (add("eve", json!(1_000_000)), add("ian", Value::Null));
    let root = dir.path().join("ada");
    fs::create_dir_all(root.join("Home/Photos/empty")).unwrap();
    let server = format!("http://{web}");
    let key = login(&server, "ada@example.com", PASS, "laptop").unwrap();
    init(&root, &Config { server, remote: "/".into(), device: "laptop".into(), key }).unwrap();
    fs::write(root.join("Home/Photos/cat.png"), b"\x89PNG cat").unwrap();
    fs::write(root.join("Home/Photos/x.svg"), "<svg/>").unwrap();
    fs::write(root.join("Home/list.md"), "# List").unwrap();
    fs::write(root.join("Home/big.bin"), vec![7; 3_000_000]).unwrap();
    let mut a = Client::open(&root).unwrap();
    a.sync().unwrap();
    Env { _dir: dir, web, ada, eve, ian, a, root }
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
        let (code, v, _) = self.ada.post("/api/link", body);
        assert_eq!(code, 200, "{v}");
        v["token"].as_str().unwrap().into()
    }
    fn share(&self, by: &Http, to: &str, path: &str, perms: i64) -> u16 {
        by.post("/api/share", json!({ "paths": [path], "email": format!("{to}@example.com"), "perms": perms })).0
    }
}

#[test]
fn files_made_in_the_browser() {
    let mut e = env();
    // The editor: a change made by somebody else is not lost under ours.
    let (code, head, body) = e.ada.raw("GET", "/api/view?path=Home%2Flist.md", "", "");
    assert!(code == 200 && body == b"# List" && head.contains("application/octet-stream"));
    // The panel reads big and unusual files in pieces.
    let part = |q: &str| e.ada.raw("GET", &format!("/api/view?path=Home%2Flist.md&{q}"), "", "");
    let (code, h, b) = part("from=2&len=3");
    assert!(code == 200 && b == b"Lis" && h.contains("X-Size: 6") && h.contains("octet-stream"), "{h}");
    assert_eq!((part("from=5&len=99").2, part("from=99&len=9").2, part("from=x&len=1").0 != 200), (b"t".to_vec(), vec![], true));
    let rev: u64 = head.split("X-Rev: ").nth(1).unwrap().split("\r\n").next().unwrap().parse().unwrap();
    let (code, v) = put(&e.ada, "Home/list.md", &format!("&base={rev}"), "# List\n- milk");
    assert!(code == 200 && v["rev"].as_u64().unwrap() > rev, "{v}");
    assert_eq!(put(&e.ada, "Home/list.md", &format!("&base={rev}"), "old").0, 409);
    e.a.sync().unwrap();
    assert_eq!(fs::read_to_string(e.root.join("Home/list.md")).unwrap(), "# List\n- milk");

    // New files and folders; a taken name gets a number, also when only the letter case differs.
    assert_eq!(put(&e.ada, "Home/list.md", "", "").1["path"], "Home/list (2).md");
    assert_eq!(put(&e.ada, "Home/LIST.md", "", "x").1["path"], "Home/LIST (3).md");
    assert_eq!(e.ada.post("/api/mkdir", json!({ "path": "Home/New" })).0, 200);
    assert_eq!(e.ada.post("/api/mkdir", json!({ "path": "Home/New" })).0, 409);
    for bad in ["Home/a:b", "Home/../x", "", "Home/", "CON.txt", ".broccolino", "Home/x "] {
        assert_eq!(put(&e.ada, bad, "", "x").0, 400, "{bad}");
    }
    assert_eq!(put(&e.ada, "Not here/x", "", "x").0, 404);
    assert_eq!(e.ada.raw("PUT", "/api/put?path=x", "", "x").0, 403, "a request of a foreign page");
    e.a.sync().unwrap();
    assert!(e.root.join("Home/New").is_dir() && e.root.join("Home/list (2).md").metadata().unwrap().len() == 0);
    // The space limit.
    let big = "x".repeat(700_000);
    assert_eq!(put(&e.eve, "a", "", &big).0, 200);
    assert_eq!(put(&e.eve, "b", "", &big).0, 413);

    // An image may be shown, but nothing that could act as a page.
    assert!(e.ada.raw("GET", &format!("/api/view?path={}", enc("Home/Photos/cat.png")), "", "").1.contains("image/png"));
    assert!(e.ada.raw("GET", &format!("/api/view?path={}", enc("Home/Photos/x.svg")), "", "").1.contains("octet-stream"));

    // A folder and several items at once as a ZIP of the announced size.
    let (code, head, zip) = e.ada.raw("GET", "/api/download?path=Home", "", "");
    assert!(code == 200 && head.contains("Home.zip") && head.contains(&format!("Content-Length: {}", zip.len())), "{head}");
    let has = |z: &[u8], n: &str| z.windows(n.len()).any(|w| w == n.as_bytes());
    assert!(zip.starts_with(b"PK\x03\x04") && has(&zip, "Home/Photos/empty/") && zip.len() > 3_000_000);
    let id = e.ada.post("/api/pick", json!({ "paths": ["Home/list.md", "Home/Photos"] })).1["pick"].as_str().unwrap().to_string();
    let zip = e.ada.raw("GET", &format!("/api/download?pick={id}"), "", "").2;
    assert!(has(&zip, "list.md") && has(&zip, "Photos/cat.png") && !has(&zip, "big"));
    assert_eq!(e.eve.get(&format!("/api/download?pick={id}")).0, 410);

    // Deleting together: a folder along with something inside it.
    assert_eq!(e.ada.post("/api/delete", json!({ "paths": ["Home/Photos/cat.png", "Home/Photos", "Home/list.md"] })).1["count"], 2);
    e.a.sync().unwrap();
    assert!(!e.root.join("Home/Photos").exists() && e.root.join("Home/big.bin").exists());
}

#[test]
fn public_links_give_exactly_what_they_say() {
    let mut e = env();
    let anyone = Http(e.web, String::new());
    let token = e.link(json!({ "paths": ["Home/Photos"], "perms": VIEW }));
    let l = format!("link={token}");
    assert_eq!(anyone.raw("GET", &format!("/s/{token}"), "", "").0, 200);
    let info = anyone.get(&format!("/api/link?{l}")).1;
    assert_eq!((&info["title"], &info["perms"], &info["from"]), (&json!("Photos"), &json!(VIEW), &json!("ada")));
    assert_eq!(names(&anyone, &l), ["cat.png", "empty", "x.svg"]);
    // Viewing is neither downloading nor changing, and there is no way out of the folder.
    assert_eq!(anyone.raw("GET", &format!("/api/view?path=cat.png&{l}"), "", "").2, b"\x89PNG cat");
    assert_eq!(anyone.get(&format!("/api/download?path=cat.png&{l}")).0, 403);
    assert_eq!(put(&anyone, "n", &format!("&{l}"), "x").0, 403);
    assert_eq!(anyone.post("/api/delete", json!({ "paths": ["cat.png"], "link": token })).0, 403);
    assert_eq!(anyone.post("/api/mkdir", json!({ "path": "n", "link": token })).0, 403);
    for p in ["..%2Flist.md", "..", "%2F", "Home%2Flist.md"] {
        assert_ne!(anyone.get(&format!("/api/view?path={p}&{l}")).0, 200, "{p}");
    }
    for p in ["overview", "shares", "links", "me", "recent", "trash", "people?q=al"] {
        assert_eq!(anyone.get(&format!("/api/{p}{}{l}", if p.contains('?') { "&" } else { "?" })).0, 401, "{p}");
    }
    assert_eq!(anyone.raw("GET", &format!("/s/{token}/open/cat.png"), "", "").2, b"\x89PNG cat");
    assert_eq!(anyone.raw("GET", &format!("/s/{token}/open/x.svg"), "", "").0, 303);
    assert_eq!(anyone.raw("GET", &format!("/s/{token}/get/cat.png"), "", "").0, 303);

    // Changing the permissions of an existing link; the address stays the same.
    let id = e.ada.get("/api/links").1[0]["id"].clone();
    assert_eq!(e.link(json!({ "id": id, "perms": VIEW | DOWNLOAD | EDIT | SHARE })), token);
    assert_eq!(e.eve.post("/api/link", json!({ "id": id, "perms": 31 })).0, 404, "foreign link");
    assert_eq!(anyone.raw("GET", &format!("/s/{token}/get/cat.png"), "", "").2, b"\x89PNG cat");
    assert!(anyone.raw("GET", &format!("/s/{token}/get/Pictures.zip"), "", "").2.starts_with(b"PK"));
    assert_eq!(put(&anyone, "empty/from a guest.txt", &format!("&{l}"), "hello").0, 200);
    assert_eq!(anyone.post("/api/delete", json!({ "paths": ["x.svg"], "link": token })).0, 200);
    assert_ne!(anyone.post("/api/delete", json!({ "paths": [""], "link": token })).0, 200, "the folder itself stays");
    assert_eq!(anyone.post("/api/link", json!({ "paths": ["cat.png"], "perms": 1, "link": token })).0, 401);
    assert_eq!(e.eve.post("/api/link", json!({ "paths": ["cat.png"], "perms": 1, "link": token })).0, 403, "a link does not give the right to share");
    e.a.sync().unwrap();
    assert!(e.root.join("Home/Photos/empty/from a guest.txt").exists() && !e.root.join("Home/Photos/x.svg").exists());

    // The link follows a folder that was renamed on the computer.
    fs::rename(e.root.join("Home/Photos"), e.root.join("Home/Pics")).unwrap();
    e.a.sync().unwrap();
    assert_eq!(names(&anyone, &l), ["cat.png", "empty"]);
    assert_eq!(e.ada.get("/api/links").1[0]["items"][0]["path"], "Home/Pics");

    // Upload only: a box people drop things into without looking inside.
    let drop = e.link(json!({ "paths": ["Home/Pics/empty"], "perms": UPLOAD }));
    assert_eq!(put(&anyone, "work.txt", &format!("&link={drop}"), "1").0, 200);
    assert_eq!(put(&anyone, "work.txt", &format!("&link={drop}"), "2").0, 200);
    assert_eq!(anyone.get(&format!("/api/list?link={drop}")).0, 403);
    assert_eq!(anyone.get(&format!("/api/view?path=work.txt&link={drop}")).0, 403);

    // Several files from different places in one link.
    let many = e.link(json!({ "paths": ["Home/list.md", "Home/Pics/cat.png"], "perms": VIEW | DOWNLOAD }));
    assert_eq!(names(&anyone, &format!("link={many}")), ["cat.png", "list.md"]);
    assert_eq!(anyone.get(&format!("/api/view?path=big.bin&link={many}")).0, 404);

    // A password and a deadline.
    let secret = e.link(json!({ "paths": ["Home/list.md"], "perms": VIEW | DOWNLOAD, "password": "sesame" }));
    assert_eq!(anyone.get(&format!("/api/link?link={secret}")).1, json!({ "locked": true }));
    assert_eq!(anyone.get(&format!("/api/list?link={secret}")).0, 423);
    assert_eq!(anyone.raw("GET", &format!("/s/{secret}/get/list.md"), "", "").0, 303);
    assert_eq!(anyone.post("/api/unlock", json!({ "link": secret, "password": "no" })).0, 403);
    let head = anyone.post("/api/unlock", json!({ "link": secret, "password": "sesame" })).2;
    let opened = Http(e.web, head.split("Set-Cookie: ").nth(1).unwrap().split(';').next().unwrap().into());
    assert_eq!(opened.raw("GET", &format!("/s/{secret}/get/list.md"), "", "").2, b"# List");
    let old = e.link(json!({ "paths": ["Home/list.md"], "perms": VIEW, "until": 1000 }));
    assert_eq!(anyone.get(&format!("/api/list?link={old}")).0, 410);
    // A new deadline revives an expired link under the same address.
    let all = e.ada.get("/api/links").1;
    let l_old = all.as_array().unwrap().iter().find(|l| l["token"] == old.as_str()).unwrap();
    assert_eq!(l_old["dead"], true);
    let r = e.ada.post("/api/link", json!({ "id": l_old["id"], "perms": VIEW, "until": 9_999_999_999i64 }));
    assert_eq!((r.0, &r.1["token"], anyone.get(&format!("/api/list?link={old}")).0), (200, &json!(old), 200));

    // A removed link stops working at once.
    assert_eq!(e.eve.post("/api/unlink", json!({ "id": id })).0, 404);
    assert_eq!(e.ada.post("/api/unlink", json!({ "id": id })).0, 200);
    assert_eq!(anyone.get(&format!("/api/list?{l}")).0, 410);
    assert_eq!(anyone.get("/api/list?link=guess").0, 410);
}

#[test]
fn people_get_exactly_the_rights_they_were_given() {
    let e = env();
    // A view-only folder and a single file are in the panel, not in the tree.
    assert_eq!(e.share(&e.ada, "eve", "Home/Photos", VIEW), 200);
    assert_eq!(e.share(&e.ada, "eve", "Home/list.md", VIEW | EDIT), 200);
    assert!(names(&e.eve, "").is_empty());
    let given = e.eve.get("/api/links").1;
    let token = |n: &str| given.as_array().unwrap().iter().find(|l| l["items"][0]["name"] == n).unwrap()["token"].as_str().unwrap().to_string();
    let (photos, list) = (token("Photos"), token("list.md"));
    assert!(given[0]["incoming"] == true && given[0]["from"]["name"] == "ada" && given[0]["items"][0]["path"].is_null());
    assert_eq!(e.eve.raw("GET", &format!("/api/view?path=cat.png&link={photos}"), "", "").0, 200);
    assert_eq!(e.eve.get(&format!("/api/download?path=cat.png&link={photos}")).0, 403);
    assert_eq!((e.ian.get(&format!("/api/list?link={photos}")).0, Http(e.web, String::new()).get(&format!("/api/list?link={photos}")).0), (410, 401));
    let head = e.eve.raw("GET", &format!("/api/view?path=list.md&link={list}"), "", "").1;
    let rev = head.split("X-Rev: ").nth(1).unwrap().split("\r\n").next().unwrap();
    assert_eq!(put(&e.eve, "list.md", &format!("&link={list}&base={rev}"), "by eve").0, 200);
    assert_eq!(e.ada.raw("GET", "/api/view?path=Home%2Flist.md", "", "").2, b"by eve");

    // Permission to download turns the folder into an ordinary one, and taking it back reverses that.
    assert_eq!(e.share(&e.ada, "eve", "Home/Photos", VIEW | DOWNLOAD | UPLOAD | SHARE), 200);
    assert_eq!((names(&e.eve, ""), e.eve.get("/api/links").1.as_array().unwrap().len()), (vec!["Photos".to_string()], 1));
    // Adding is allowed, but changing and deleting is not.
    assert_eq!(put(&e.eve, "Photos/new.txt", "", "x").0, 200);
    assert_eq!(names(&e.ada, &format!("path={}", enc("Home/Photos"))).len(), 4);
    let rev = e.eve.get(&format!("/api/versions?path={}", enc("Photos/cat.png"))).1["items"][0]["rev"].clone();
    assert_eq!(put(&e.eve, "Photos/cat.png", &format!("&base={rev}"), "x").0, 403);
    assert_eq!(e.eve.post("/api/delete", json!({ "paths": ["Photos/cat.png"] })).0, 403);

    // Nobody can pass on more than they have.
    assert_eq!(e.share(&e.eve, "ian", "Photos", VIEW | DOWNLOAD | EDIT), 409);
    assert_eq!(e.share(&e.eve, "ada", "Photos", VIEW | DOWNLOAD), 409);
    assert_eq!(e.share(&e.eve, "ian", "Photos", VIEW | DOWNLOAD | UPLOAD), 200);
    assert_eq!(e.share(&e.ian, "eve", "Photos", VIEW), 403);
    assert_eq!(names(&e.ian, "path=Photos").len(), 4);
    let (code, v, _) = e.eve.post("/api/link", json!({ "paths": ["Photos/cat.png"], "perms": VIEW | DOWNLOAD }));
    assert_eq!(code, 200, "{v}");
    let public = format!("/s/{}/get/cat.png", v["token"].as_str().unwrap());
    let anyone = Http(e.web, String::new());
    assert_eq!(anyone.raw("GET", &public, "", "").0, 200);
    assert_eq!(e.ada.get("/api/shares").1[0]["guests"].as_array().unwrap().len(), 2, "the owner sees everyone");
    // Fewer rights for Eve mean fewer rights for Ian.
    assert_eq!(e.share(&e.ada, "eve", "Home/Photos", VIEW | DOWNLOAD | SHARE), 200);
    assert_eq!(e.ian.get("/api/shares").1[0]["perms"], VIEW | DOWNLOAD);
    assert_eq!(e.share(&e.ada, "eve", "Home/Photos", VIEW | DOWNLOAD), 200);
    assert!(names(&e.ian, "").is_empty());
    assert_eq!(anyone.raw("GET", &public, "", "").0, 303);
    assert_eq!(e.share(&e.ada, "eve", "Home/Photos", VIEW), 200);
    assert!(names(&e.eve, "").is_empty() && e.ada.get("/api/shares").1.as_array().unwrap().is_empty());

    // Passing on what is seen only in the panel ends together with its source.
    assert_eq!(e.share(&e.ada, "eve", "Home/list.md", VIEW | DOWNLOAD | SHARE), 200);
    let (code, v, _) = e.eve.post("/api/link", json!({ "paths": ["list.md"], "perms": VIEW | DOWNLOAD, "link": list }));
    assert_eq!(code, 200, "{v}");
    let public = format!("/s/{}/get/list.md", v["token"].as_str().unwrap());
    assert_eq!(anyone.raw("GET", &public, "", "").2, b"by eve");
    let id = e.eve.get("/api/links").1.as_array().unwrap().iter().find(|l| l["token"] == list.as_str()).unwrap()["id"].clone();
    assert_eq!(e.ada.post("/api/unlink", json!({ "id": id })).0, 200);
    assert_eq!(anyone.raw("GET", &public, "", "").0, 303);

    // No right at all is not a share.
    assert_eq!(e.share(&e.ada, "eve", "Home", 0), 400);
    assert_eq!(e.share(&e.ada, "eve", "Home", SHARE), 400);
}

#[test]
fn program_connects_through_the_panel_port() {
    // `env` connects with an http:// address, the same way as through a proxy, only without TLS.
    let mut e = env();
    fs::write(e.root.join("huge"), vec![1; 20_000_000]).unwrap();
    e.a.sync().unwrap();
    assert_eq!(e.ada.get("/api/me").1["devices"][0]["name"], "laptop");
    assert_eq!(e.ada.get("/api/list").1[1]["size"], 20_000_000);
    // A proxy that does not let Upgrade through.
    assert_eq!(e.ada.raw("GET", "/sync", "", "").0, 426);
    let plain = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = plain.local_addr().unwrap();
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut s, _) = plain.accept().unwrap();
        let _ = s.read(&mut [0; 2000]);
        s.write_all(b"HTTP/1.1 426 Upgrade Required\r\nContent-Length: 0\r\n\r\n").unwrap();
    });
    let err = login(&format!("http://{at}"), "ada@example.com", PASS, "x").err().unwrap();
    assert!(format!("{err:#}").contains("Websockets"), "{err:#}");
}
