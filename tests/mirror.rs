//! The backup server: its copy, and what devices do when it takes the place of the main one.
use broccolino::client::{init, init_virtual, login, Client, Config};
use broccolino::server::{mirror::Copy, Keep, Server};
use broccolino::util::to_hex;
use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

mod common;
use common::Http;

const PASS: &str = "test password";
const PROGRAM: &str = env!("CARGO_BIN_EXE_broc-server");

struct Running {
    addr: String,
    key: [u8; 32],
    web: Http,
}

fn keep() -> Keep {
    Keep { pack_size: 100_000, ..Keep::default() }
}

/// With an owner's account, signed in.
fn start(data: &Path) -> Running {
    let s = Server::bind(data, "127.0.0.1:0", keep()).unwrap();
    let mut web = Http(s.web("127.0.0.1:0").unwrap(), String::new());
    let (addr, key) = (s.addr().to_string(), s.key());
    std::thread::spawn(move || s.run());
    let head = web.post("/api/setup", json!({ "key": to_hex(&key), "email": "ja@example.com", "password": PASS })).2;
    web.1 = head.split("Set-Cookie: ").nth(1).unwrap().split(';').next().unwrap().into();
    Running { addr, key, web }
}

/// The program of the backup server as a separate process, because it has to be stoppable at any moment.
struct Backup(std::process::Child, PathBuf);

impl Backup {
    fn start(data: &Path, s: &Running) -> Backup {
        Backup::start_with(data, s, |c| c)
    }
    fn start_with(data: &Path, s: &Running, more: impl Fn(&mut Command) -> &mut Command) -> Backup {
        fs::create_dir_all(data).unwrap();
        fs::write(data.join("key.txt"), to_hex(&s.key)).unwrap();
        let mut c = Command::new(PROGRAM);
        c.arg("--data").arg(data).args(["--listen", "127.0.0.1:0", "--copy-of", &s.addr]);
        Backup(more(&mut c).spawn().unwrap(), data.join("lock"))
    }
}

impl Drop for Backup {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
        // The process that keeps the copy notices that the one watching over it is gone.
        let end = Instant::now() + Duration::from_secs(20);
        while fs::File::open(&self.1).is_ok_and(|f| f.try_lock().is_err()) {
            assert!(Instant::now() < end, "the copy is still working");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Running {
    fn state(&self) -> Value {
        self.web.get("/api/admin/users").1["backup"].take()
    }
    /// Waits until the copy has everything that is here now.
    fn copied(&self) {
        // Changes are noticed within a second.
        std::thread::sleep(Duration::from_millis(1300));
        let end = Instant::now() + Duration::from_secs(30);
        while self.state()["current"] != true {
            assert!(Instant::now() < end, "{}", self.state());
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    fn client(&self, root: &Path, key: broccolino::client::AccessKey, cloud: bool) -> Client {
        fs::create_dir_all(root).unwrap();
        let cfg = Config { server: self.addr.clone(), remote: "/".into(), device: root.file_name().unwrap().to_str().unwrap().into(), key };
        if cloud { init_virtual(root, &cfg, false) } else { init(root, &cfg) }.unwrap();
        Client::open(root).unwrap()
    }
}

/// Windows must not remember a virtual drive that is gone.
struct Drive(PathBuf);

impl Drop for Drive {
    fn drop(&mut self) {
        if cfg!(windows) {
            if let Err(e) = broccolino::client::leave_virtual(&self.0) {
                eprintln!("not disconnected: {e:#}");
            }
        }
    }
}

/// The program that serves a virtual drive cannot read from it itself, so another one does.
fn read(p: &Path) -> Vec<u8> {
    if !cfg!(windows) {
        return fs::read(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    }
    let to = tempfile::tempdir().unwrap();
    let o = std::process::Command::new("cmd").args(["/D", "/C", "copy", "/B"]).arg(p).arg(to.path().join("x")).output().unwrap();
    assert!(o.status.success(), "{}: {o:?}", p.display());
    fs::read(to.path().join("x")).unwrap()
}

fn noise(n: u32, seed: u32) -> Vec<u8> {
    (0..n / 4).flat_map(|i| ((i + 1).wrapping_mul(2654435761).rotate_left(i % 31) ^ seed.wrapping_mul(i | 1)).to_le_bytes()).collect()
}

/// Moves a device to another address of the server, as a domain name would.
fn move_to(root: &Path, addr: &str) {
    let c = rusqlite::Connection::open(root.join(".broccolino/state.db")).unwrap();
    c.execute("UPDATE kv SET v=? WHERE k='server'", [addr.as_bytes()]).unwrap();
}

fn rows(db: &Path, q: &str) -> Vec<String> {
    let c = rusqlite::Connection::open(db).unwrap();
    let mut q = c.prepare(q).unwrap();
    let n = q.column_count();
    let r = q.query_map([], |r| Ok((0..n).map(|i| format!("{:?}", r.get_ref(i).unwrap())).collect::<Vec<_>>().join("|"))).unwrap();
    r.map(|x| x.unwrap()).collect()
}

fn same_databases(a: &Path, b: &Path) {
    let mut names = vec!["meta.db".to_string()];
    names.extend(fs::read_dir(a.join("spaces")).into_iter().flatten().flatten().map(|e| format!("spaces/{}/meta.db", e.file_name().to_str().unwrap())));
    for n in &names {
        for t in ["entries", "history", "mounts", "kv"] {
            let q = format!("SELECT * FROM {t} ORDER BY 1");
            assert!(rows(&a.join(n), &q) == rows(&b.join(n), &q), "{n} {t}");
        }
    }
    for t in ["users", "devices", "members", "links", "settings"] {
        let q = format!("SELECT * FROM {t} ORDER BY 1, 2");
        assert!(rows(&a.join("accounts.db"), &q) == rows(&b.join("accounts.db"), &q), "{t}");
    }
    for q in ["SELECT * FROM pictures", "SELECT * FROM settings"] {
        assert!(rows(&a.join("look.db"), q) == rows(&b.join("look.db"), q), "{q}");
    }
    assert_eq!(fs::read_dir(b.join("spaces")).map_or(0, |d| d.count()), names.len() - 1);
}

fn size(data: &Path) -> u64 {
    fs::read_dir(data.join("packs")).unwrap().flatten().filter(|e| e.path().extension().unwrap() == "pack").map(|e| e.metadata().unwrap().len()).sum()
}

#[test]
fn copy_follows_every_change() {
    let d = tempfile::tempdir().unwrap();
    let (srv, copy) = (d.path().join("srv"), d.path().join("copy"));
    let s = start(&srv);
    assert!(s.state().is_null());
    let ra = d.path().join("a");
    let mut a = s.client(&ra, s.key.into(), false);
    fs::write(ra.join("big"), noise(3_000_000, 1)).unwrap();
    fs::write(ra.join("small"), "1").unwrap();
    a.sync().unwrap();
    let b = Backup::start(&copy, &s);
    s.copied();
    same_databases(&srv, &copy);

    // Files, versions, moves, deletions, accounts, shares.
    fs::write(ra.join("small"), "2").unwrap();
    fs::rename(ra.join("big"), ra.join("moved")).unwrap();
    fs::create_dir(ra.join("shared")).unwrap();
    fs::write(ra.join("shared/x"), noise(200_000, 2)).unwrap();
    a.sync().unwrap();
    let code = s.web.post("/api/admin/add_user", json!({ "email": "eve@example.com", "name": "Eve", "quota": null })).1["code"].take();
    Http(s.web.0, String::new()).post("/api/use_code", json!({ "code": code, "password": PASS }));
    let eve = s.web.get("/api/people?q=eve").1[0]["id"].clone();
    let r = s.web.post("/api/share", json!({ "path": "shared", "paths": ["shared"], "user": eve, "perms": 23 }));
    assert_eq!(r.0, 200, "{}", r.1);
    s.copied();
    same_databases(&srv, &copy);
    fs::remove_file(ra.join("small")).unwrap();
    a.sync().unwrap();
    assert_eq!(s.web.post("/api/avatar", json!({ "seed": "00112233445566778899aabb" })).0, 200);
    assert_eq!(s.web.post("/api/admin/brand", json!({ "name": "Blue", "main": "#2f6fde", "tint": "#808080" })).0, 200);
    s.web.post("/api/empty_trash", json!({ "path": "" }));
    s.copied();
    same_databases(&srv, &copy);

    // A break in the connection: only what changed travels, and nothing is missing.
    drop(b);
    for i in 0..20 {
        fs::write(ra.join(format!("while off {i}")), noise(40_000, i)).unwrap();
        a.sync().unwrap();
    }
    fs::remove_file(ra.join("while off 3")).unwrap();
    a.sync().unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(s.state()["online"], false);
    let b = Backup::start(&copy, &s);
    s.copied();
    same_databases(&srv, &copy);
    // An account disappears together with its data.
    assert_eq!(s.web.post("/api/admin/delete_user", json!({ "id": eve })).0, 200);
    s.copied();
    same_databases(&srv, &copy);
    // The copy is not larger than the original.
    assert!(size(&copy) <= size(&srv), "{} {}", size(&copy), size(&srv));

    // A second copy is refused while the first one is connected, and so is a wrong key.
    let other = Backup::start(&d.path().join("other"), &s);
    std::thread::sleep(Duration::from_millis(1500));
    assert!(!d.path().join("other/meta.db").exists());
    drop((other, b));
    let end = Instant::now() + Duration::from_secs(20);
    while s.state()["online"] == true {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(200));
    }
    assert_eq!(s.web.post("/api/admin/forget_backup", json!({})).0, 200);
    assert!(s.state().is_null());
    let key = login(&s.addr, "ja@example.com", PASS, "x").unwrap();
    assert!(key.to_bytes() != s.key, "a device never gets the key of the server");
    // The data of an ordinary server is never overwritten.
    assert!(Copy::open(&srv, "127.0.0.1:1", keep()).is_err());
    let own = d.path().join("own");
    drop(Server::bind(&own, "127.0.0.1:0", keep()).unwrap());
    assert!(Copy::open(&own, "127.0.0.1:1", keep()).err().unwrap().to_string().contains("ordinary server"));
}

#[test]
fn copy_takes_over_and_devices_agree() {
    let d = tempfile::tempdir().unwrap();
    let copy = d.path().join("copy");
    let s = start(&d.path().join("srv"));
    let (ra, rb, rc): (PathBuf, PathBuf, PathBuf) = (d.path().join("a"), d.path().join("b"), d.path().join("c"));
    let device = |n: &str| login(&s.addr, "ja@example.com", PASS, n).unwrap();
    let mut a = s.client(&ra, device("a"), false);
    let mut b = s.client(&rb, device("b"), false);
    let _drive = Drive(rc.clone());
    let mut c = s.client(&rc, device("c"), cfg!(windows));
    fs::create_dir(ra.join("dir")).unwrap();
    for (n, t) in [("same", "1"), ("changed", "1"), ("changed twice", "1"), ("deleted later", "1"), ("dir/moved", "a file that will move"), ("offline", "1")] {
        fs::write(ra.join(n), t).unwrap();
    }
    fs::write(ra.join("big"), noise(3_000_000, 1)).unwrap();
    a.sync().unwrap();
    b.sync().unwrap();
    let backup = Backup::start(&copy, &s);
    s.copied();
    drop(backup);

    // The copy was off when all this happened, and then the main server is gone. The devices have it.
    fs::write(ra.join("changed"), "2").unwrap();
    fs::write(ra.join("changed twice"), "2").unwrap();
    fs::write(ra.join("new"), noise(200_000, 2)).unwrap();
    fs::remove_file(ra.join("deleted later")).unwrap();
    fs::rename(ra.join("dir/moved"), ra.join("moved here")).unwrap();
    a.sync().unwrap();
    b.sync().unwrap();
    c.sync().unwrap(); // the drive has it all without content
    fs::write(rb.join("changed twice"), "3").unwrap();
    b.sync().unwrap();
    fs::write(rb.join("offline"), "2").unwrap(); // not sent any more
    drop((a, b, c));

    let s2 = start(&copy);
    assert_eq!(s2.key, s.key);
    [&ra, &rb, &rc].iter().for_each(|r| move_to(r, &s2.addr));
    let open = |r: &Path| Client::open(r).unwrap();
    let (mut a, mut b, mut c) = (open(&ra), open(&rb), open(&rc));
    c.sync().unwrap(); // first the one that has nothing to give
    for _ in 0..2 {
        b.sync().unwrap();
        a.sync().unwrap();
    }
    c.sync().unwrap();
    for r in [&ra, &rb, &rc] {
        let t = |n: &str| String::from_utf8(read(&r.join(n))).unwrap();
        assert_eq!([t("same"), t("changed"), t("offline"), t("moved here")], ["1", "2", "2", "a file that will move"], "{}", r.display());
        assert_eq!(read(&r.join("new")), noise(200_000, 2));
        assert_eq!(read(&r.join("big")), noise(3_000_000, 1));
        // Nobody knows which of the two versions the lost server had last, so none is lost. The name stays with the one
        // whose device was the first to come back; a virtual drive has only the names, so it has nothing to give.
        let (first, second) = if cfg!(windows) { ("3", "2") } else { ("2", "3") };
        assert_eq!(t("changed twice"), first);
        let other: Vec<String> = fs::read_dir(r).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).filter(|n| n.contains("(conflict")).collect();
        assert!(other.len() == 1 && other[0].starts_with("changed twice") && t(&other[0]) == second, "{other:?}");
    }
    for c in [&mut a, &mut b, &mut c] {
        assert_eq!(c.sync().unwrap().summary(), None);
    }

    // A new backup server of the one that took over, and once more the same.
    let second = d.path().join("second");
    let backup = Backup::start(&second, &s2);
    s2.copied();
    drop(backup);
    fs::write(ra.join("same"), "after the second one").unwrap();
    a.sync().unwrap();
    drop(a);
    let s3 = start(&second);
    move_to(&ra, &s3.addr);
    open(&ra).sync().unwrap();
    let re = d.path().join("e");
    s3.client(&re, s3.key.into(), false).sync().unwrap();
    assert_eq!(fs::read_to_string(re.join("same")).unwrap(), "after the second one");
    assert_eq!(fs::read(re.join("new")).unwrap(), noise(200_000, 2));
}

/// Stopped again and again in the middle of the work, the copy still ends up whole.
#[test]
fn copy_survives_interruptions() {
    let d = tempfile::tempdir().unwrap();
    let (srv, copy) = (d.path().join("srv"), d.path().join("copy"));
    let s = start(&srv);
    let ra = d.path().join("a");
    let mut a = s.client(&ra, s.key.into(), false);
    for round in 0..12u32 {
        for i in 0..30 {
            fs::write(ra.join(format!("{}", (round * 7 + i) % 50)), noise(20_000 + round * 1000, round * 100 + i)).unwrap();
        }
        if round > 0 {
            let _ = fs::remove_file(ra.join(format!("{}", round * 3)));
        }
        a.sync().unwrap();
        let b = Backup::start(&copy, &s);
        std::thread::sleep(Duration::from_millis(30 + 25 * round as u64));
        drop(b);
    }
    let _b = Backup::start(&copy, &s);
    s.copied();
    same_databases(&srv, &copy);
    drop(_b);
    let s2 = start(&copy);
    let rb = d.path().join("b");
    s2.client(&rb, s2.key.into(), false).sync().unwrap();
    let files = |r: &Path| fs::read_dir(r).unwrap().flatten().filter(|e| e.path().is_file()).map(|e| (e.file_name(), fs::read(e.path()).unwrap())).collect::<std::collections::BTreeMap<_, _>>();
    assert!(files(&ra) == files(&rb));
}

/// A page with one release, whose only file is this one.
fn releases(name: String, file: Vec<u8>, digest: String) -> String {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = l.local_addr().unwrap();
    std::thread::spawn(move || {
        for mut s in l.incoming().flatten() {
            let head = broccolino::net::read_head(&mut s).unwrap();
            let found = head.starts_with(&format!("GET /tags/v{} ", broccolino::VERSION));
            let list = json!({ "tag_name": format!("v{}", broccolino::VERSION), "assets": [{ "name": name, "size": file.len(), "digest": format!("sha256:{digest}"), "browser_download_url": format!("http://{at}/file") }] });
            let b = if head.starts_with("GET /file ") { file.clone() } else if found { list.to_string().into_bytes() } else { b"{}".to_vec() };
            let _ = write!(s, "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n", b.len()).and_then(|_| s.write_all(&b));
        }
    });
    format!("http://{at}/latest")
}

/// An older backup server takes the version of the main one; when that is impossible, it says why and goes on copying.
#[test]
fn copy_takes_the_version_of_the_server() {
    let d = tempfile::tempdir().unwrap();
    let s = start(&d.path().join("srv"));
    let mut a = s.client(&d.path().join("a"), s.key.into(), false);
    let name = format!("broc-server-{}-{}-{}.zst", broccolino::VERSION, std::env::consts::OS, std::env::consts::ARCH);
    let sum = |b: &[u8]| to_hex(ring::digest::digest(&ring::digest::SHA256, b).as_ref());
    let good = zstd::encode_all(&fs::read(PROGRAM).unwrap()[..], 1).unwrap();
    let junk = zstd::encode_all(&b"this is not a program"[..], 1).unwrap();
    let wait = |what: &str, ok: &dyn Fn(&Value) -> bool| {
        let end = Instant::now() + Duration::from_secs(40);
        while !ok(&s.state()) {
            assert!(Instant::now() < end, "{what}: {}", s.state());
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let old = |copy: &Path, place: String, more: &'static [&'static str]| {
        Backup::start_with(copy, &s, |c| c.args(more).env("BROCCOLINO_VERSION", "0.5.0").env("BROCCOLINO_UPDATES", &place))
    };
    let copy = d.path().join("copy");
    let program = copy.join("program").join(format!("broc-server-{}{}", broccolino::VERSION, std::env::consts::EXE_SUFFIX));
    let mut round = 0;
    let mut change = || {
        round += 1;
        fs::write(d.path().join("a/file"), noise(50_000, round)).unwrap();
        a.sync().unwrap();
        s.copied();
        same_databases(&d.path().join("srv"), &copy);
    };
    // What cannot be used is never started.
    for (trouble, name, file, digest) in [
        ("there is no program of this version", "other".to_string(), &good, sum(&good)),
        ("the downloaded file is damaged", name.clone(), &good, sum(&junk)),
        ("this version does not start", name.clone(), &junk, sum(&junk)),
    ] {
        let _b = old(&copy, releases(name, file.clone(), digest), &[]);
        wait(trouble, &|v| v["trouble"].as_str().is_some_and(|t| t.starts_with(trouble)) && v["version"] == "0.5.0");
        assert!(!program.exists());
        change();
    }
    let place = releases(name, good.clone(), sum(&good));
    {
        let _b = old(&copy, place.clone(), &["--no-updates"]);
        wait("without updates", &|v| v["version"] == "0.5.0" && v["current"] == true);
        change();
        assert!(!program.exists() && s.state()["trouble"] == "");
    }
    {
        let _b = old(&copy, place.clone(), &[]);
        wait("the new version", &|v| v["version"] == broccolino::VERSION && v["current"] == true && v["trouble"] == "");
        assert!(program.exists());
        change();
    }
    // After a restart it is used at once, and a damaged one is left aside.
    {
        let _b = old(&copy, "http://127.0.0.1:1/latest".into(), &[]);
        wait("the same version again", &|v| v["version"] == broccolino::VERSION && v["current"] == true);
    }
    fs::write(&program, "this is not a program").unwrap();
    {
        let _b = old(&copy, place, &[]);
        wait("the previous version", &|v| v["version"] == "0.5.0" && v["trouble"].as_str().is_some_and(|t| t.starts_with("this version does not start")));
        change();
    }
    // In the place of the main server it is an ordinary one.
    start(&copy);
    assert!(!copy.join("program").exists());
}
