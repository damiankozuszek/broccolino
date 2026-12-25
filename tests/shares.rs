//! Udostępnianie folderów między kontami, prawdziwymi klientami i przez panel.
use broccolino::client::{init, login, Client, Config};
use broccolino::server::{Keep, Server};
use broccolino::util::to_hex;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

mod common;
use common::Http;

const PASS: &str = "testowe hasło";

struct Env {
    dir: tempfile::TempDir,
    addr: String,
    web: std::net::SocketAddr,
    users: Vec<Http>,
}

const NAMES: [&str; 3] = ["ala", "bob", "cyd"];

impl Env {
    /// Ala jest administratorką i właścicielką serwera, reszta to zwykłe konta.
    fn new(quota: Option<u64>) -> Env {
        let dir = tempfile::tempdir().unwrap();
        let s = Server::bind(&dir.path().join("server"), "127.0.0.1:0", Keep::default()).unwrap();
        let (addr, key, web) = (s.addr().to_string(), s.key(), s.web("127.0.0.1:0").unwrap());
        std::thread::spawn(move || s.run());
        let enter = |path: &str, body: Value| {
            let (code, v, head) = Http(web, String::new()).post(path, body);
            assert_eq!(code, 200, "{path} {v}");
            Http(web, head.split("Set-Cookie: ").nth(1).unwrap().split(';').next().unwrap().into())
        };
        let mut users = vec![enter("/api/setup", json!({ "key": to_hex(&key), "email": "ala@d.pl", "name": "ala", "password": PASS }))];
        for n in &NAMES[1..] {
            let r = users[0].post("/api/admin/add_user", json!({ "email": format!("{n}@d.pl"), "name": n, "quota": quota })).1;
            users.push(enter("/api/use_code", json!({ "code": r["code"], "password": PASS })));
        }
        Env { dir, addr, web, users }
    }
    fn client(&self, u: usize, device: &str) -> (Client, PathBuf) {
        let root = self.dir.path().join(device);
        fs::create_dir_all(&root).unwrap();
        let key = login(&self.addr, &format!("{}@d.pl", NAMES[u]), PASS, device).unwrap();
        init(&root, &Config { server: self.addr.clone(), remote: "/".into(), device: device.into(), key }).unwrap();
        (Client::open(&root).unwrap(), root)
    }
    fn share(&self, by: usize, path: &str, to: usize, write: bool) -> (u16, Value) {
        let r = self.users[by].post("/api/share", json!({ "path": path, "email": format!("{}@d.pl", NAMES[to]), "perms": if write { 23 } else { 3 } }));
        (r.0, r.1)
    }
    fn shares(&self, u: usize) -> Vec<Value> {
        self.users[u].get("/api/shares").1.as_array().unwrap().clone()
    }
    fn used(&self, u: usize) -> u64 {
        self.users[u].get("/api/me").1["used"].as_u64().unwrap()
    }
}

fn tree(root: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    fn go(root: &Path, d: &Path, out: &mut BTreeMap<String, Option<Vec<u8>>>) {
        for e in fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            let rel = p.strip_prefix(root).unwrap().to_str().unwrap().replace('\\', "/");
            if p.is_dir() && rel != ".broccolino" {
                out.insert(rel, None);
                go(root, &p, out);
            } else if p.is_file() {
                out.insert(rel, fs::read(&p).ok());
            }
        }
    }
    let mut out = BTreeMap::new();
    go(root, root, &mut out);
    out
}

#[test]
fn shared_folder_lives_in_both_trees() {
    let e = Env::new(Some(1_000_000));
    let ((mut a, ra), (mut b, rb), (mut c, rc)) = (e.client(0, "a"), e.client(1, "b"), e.client(2, "c"));
    fs::create_dir_all(ra.join("Dom/Zdjęcia/puste")).unwrap();
    fs::write(ra.join("Dom/Zdjęcia/1"), vec![1; 400_000]).unwrap();
    fs::write(ra.join("Dom/tajne"), "t").unwrap();
    a.sync().unwrap();
    fs::create_dir(rb.join("Zdjęcia")).unwrap(); // ta nazwa jest już u Boba zajęta
    b.sync().unwrap();

    assert_eq!(e.share(0, "Dom/Brak", 1, true).0, 404);
    let found = e.users[0].get("/api/people?q=bo").1;
    assert_eq!((&found[0]["name"], &found[0]["email"], found.as_array().unwrap().len()), (&json!("bob"), &json!("b…@d.pl"), 1));
    assert_eq!(e.users[0].post("/api/share", json!({ "path": "Dom/Brak", "perms": 3, "user": found[0]["id"] })).0, 404, "osoba z listy, zły folder");
    assert_eq!(Http(e.web, String::new()).get("/api/people?q=bo").0, 401);
    assert_eq!(e.share(0, "Dom/Zdjęcia", 0, true).0, 409);
    assert_eq!(e.users[0].post("/api/share", json!({ "path": "Dom/Zdjęcia", "email": "nikt@d.pl" })).0, 404);
    assert_eq!(Http(e.web, String::new()).post("/api/share", json!({ "path": "Dom/Zdjęcia", "email": "bob@d.pl" })).0, 401);
    assert_eq!(e.share(0, "Dom/Zdjęcia", 1, true).0, 200);
    assert_eq!(e.share(0, "Dom/Zdjęcia", 2, false).0, 200);
    b.sync().unwrap();
    c.sync().unwrap();
    let (zb, zc) = (rb.join("Zdjęcia (ala)"), rc.join("Zdjęcia"));
    assert_eq!(tree(&zb), tree(&ra.join("Dom/Zdjęcia")));
    assert_eq!(tree(&zc), tree(&zb));
    assert!(!tree(&rc).contains_key("tajne"));
    assert_eq!((e.used(0), e.used(1), e.used(2)), (400_001, 0, 0), "miejsce zajmuje tylko właściciel");
    assert_eq!(e.share(1, "Zdjęcia (ala)", 2, true).0, 403, "bez prawa do tego cudzego nie udostępnia się dalej");

    // Zmiany w obie strony; plik większy niż limit Boba liczy się u Ali, a ta limitu nie ma.
    fs::write(zb.join("2"), vec![2; 1_500_000]).unwrap();
    fs::remove_file(zb.join("1")).unwrap();
    b.sync().unwrap();
    assert!(b.pending().is_empty());
    a.sync().unwrap();
    c.sync().unwrap();
    assert_eq!(tree(&ra.join("Dom/Zdjęcia")), tree(&zb));
    assert_eq!(tree(&zc), tree(&zb));
    assert_eq!((e.used(0), e.used(1)), (1_900_001, 0));
    assert_eq!(e.users[0].get("/api/trash").1["items"][0]["path"], "Dom/Zdjęcia/1");
    let recent = e.users[0].get("/api/recent").1;
    assert_eq!(recent[0]["device"], "b · bob");

    // Tylko do odczytu: nowe i zmienione pliki zostają u Cyda, a usunięte wracają.
    fs::write(zc.join("moje"), "c").unwrap();
    fs::remove_file(zc.join("2")).unwrap();
    let s = c.sync().unwrap();
    assert_eq!((s.read_only, c.pending()), (1, vec!["Zdjęcia/moje"]));
    assert!(zc.join("moje").exists() && zc.join("2").exists());
    assert_eq!(e.users[2].post("/api/delete", json!({ "path": "Zdjęcia/2" })).0, 403);
    fs::remove_file(zc.join("moje")).unwrap();

    // Zmiana nazwy u siebie nikogo innego nie rusza, a udostępnianie działa dalej.
    fs::create_dir(rb.join("Od Ali")).unwrap();
    fs::rename(&zb, rb.join("Od Ali/foto")).unwrap();
    fs::rename(&zc, rc.join("obrazki")).unwrap();
    fs::rename(ra.join("Dom"), ra.join("Mieszkanie")).unwrap();
    for x in [&mut b, &mut c, &mut a] {
        x.sync().unwrap();
    }
    let (za, zb, zc) = (ra.join("Mieszkanie/Zdjęcia"), rb.join("Od Ali/foto"), rc.join("obrazki"));
    assert_eq!((&e.shares(1)[0]["path"], &e.shares(2)[0]["path"]), (&json!("Od Ali/foto"), &json!("obrazki")));
    fs::write(zb.join("3"), "b").unwrap();
    b.sync().unwrap();
    fs::write(za.join("4"), "a").unwrap();
    a.sync().unwrap();
    for x in [&mut b, &mut c, &mut a] {
        x.sync().unwrap();
    }
    assert!(za.join("3").exists() && zb.join("4").exists());
    assert_eq!((tree(&za), tree(&zc)), (tree(&zb), tree(&zb)));
    assert_eq!((e.used(1), e.used(2)), (0, 0));

    // Usunięcie całego folderu przez odbiorcę to rezygnacja.
    fs::remove_dir_all(&zb).unwrap();
    b.sync().unwrap();
    a.sync().unwrap();
    assert!(za.join("3").exists() && e.shares(1).is_empty());
    assert_eq!(e.users[1].get("/api/trash").1["items"], json!([]), "cudze pliki nie zostają w koszu");
    // Odebranie dostępu usuwa folder u odbiorcy.
    let id = e.shares(0)[0]["id"].clone();
    assert_eq!(e.users[1].post("/api/unshare", json!({ "id": id, "user": 3 })).0, 409, "Bob nie jest właścicielem");
    let cyd = e.shares(0)[0]["guests"][0]["id"].clone();
    assert_eq!(e.users[0].post("/api/unshare", json!({ "id": id, "user": cyd })).0, 200);
    c.sync().unwrap();
    assert!(!zc.exists() && za.join("3").exists() && e.shares(0).is_empty());

    // Usunięte konto właściciela zabiera swoje foldery, a pliki odbiorców zostają.
    fs::create_dir(rb.join("Boba")).unwrap();
    fs::write(rb.join("Boba/x"), "x").unwrap();
    b.sync().unwrap();
    assert_eq!(e.share(1, "Boba", 2, true).0, 200);
    fs::write(rc.join("cyda"), "y").unwrap();
    c.sync().unwrap();
    assert!(rc.join("Boba/x").exists());
    let bob = e.users[0].get("/api/admin/users").1["users"].as_array().unwrap().iter().find(|u| u["name"] == "bob").unwrap()["id"].clone();
    assert_eq!(e.users[0].post("/api/admin/delete_user", json!({ "id": bob })).0, 200);
    c.sync().unwrap();
    assert!(!rc.join("Boba").exists() && rc.join("cyda").exists());
}

/// Miejsce w udostępnionym folderze wyznacza limit właściciela, nie odbiorcy.
#[test]
fn owner_quota_counts() {
    let e = Env::new(Some(1_000_000));
    let ((mut b, rb), (mut c, rc)) = (e.client(1, "b"), e.client(2, "c"));
    fs::create_dir(rb.join("W")).unwrap();
    b.sync().unwrap();
    assert_eq!(e.share(1, "W", 2, true).0, 200);
    c.sync().unwrap();
    fs::write(rc.join("W/a"), vec![1; 700_000]).unwrap();
    fs::write(rc.join("swoje"), vec![2; 700_000]).unwrap();
    c.sync().unwrap();
    assert!(c.pending().is_empty());
    assert_eq!((e.used(1), e.used(2)), (700_000, 700_000));
    fs::write(rc.join("W/b"), vec![3; 700_000]).unwrap();
    // Przeniesienie własnego pliku do cudzego folderu też zajmuje tam miejsce.
    fs::rename(rc.join("swoje"), rc.join("W/c")).unwrap();
    assert_eq!(c.sync().unwrap().over_quota, 2);
    fs::File::create(rc.join("W/ogromny")).unwrap().set_len(20_000_000).unwrap();
    let s = c.sync().unwrap();
    assert_eq!((s.over_quota, s.bytes_up), (3, 0));
    assert_eq!(e.used(1), 700_000);
}

struct Rng(u64);
impl Rng {
    fn next(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % n
    }
}

/// Trzy konta naraz zmieniają, przenoszą i kasują w udostępnionych folderach, także zagnieżdżonych.
fn chaos(seed: u64) {
    let e = Env::new(None);
    let mut c: Vec<_> = (0..3).map(|u| e.client(u, NAMES[u])).collect();
    fs::create_dir_all(c[0].1.join("S/sub")).unwrap();
    fs::create_dir_all(c[1].1.join("T")).unwrap();
    c.iter_mut().for_each(|x| { x.0.sync().unwrap(); });
    // S: Ala -> Bob (zapis) i Cyd (odczyt); S/sub: Ala -> Cyd (zapis); T: Bob -> Ala (zapis)
    for (by, p, to, w) in [(0, "S", 1, true), (0, "S", 2, false), (0, "S/sub", 2, true), (1, "T", 0, true)] {
        assert_eq!(e.share(by, p, to, w).0, 200);
    }
    c.iter_mut().for_each(|x| { x.0.sync().unwrap(); });
    // Gdzie każdy ma foldery, w których wolno mu pisać.
    let mut at: Vec<Vec<String>> = vec![vec!["S".into(), "T".into(), "S/sub".into()], vec!["S".into(), "T".into()], vec!["sub".into()]];
    let mut r = Rng(seed * 7919 + 1);
    let names = ["x", "y", "d", "e.txt"];
    let mut alive: Vec<Vec<u8>> = Vec::new();
    let mut moves = 0;
    let sync = |x: &mut Client, what: &str| {
        x.sync().unwrap_or_else(|err| panic!("seed {seed}, {what}: {err:#}"));
    };
    for step in 0..60 {
        let i = r.next(3);
        let root = c[i].1.clone();
        let inside = r.next(5) > 0;
        let mut p = root.clone();
        if inside {
            p.push(&at[i][r.next(at[i].len())]);
        }
        for _ in 0..=r.next(2) {
            p.push(names[r.next(names.len())]);
        }
        let under = |p: &Path| -> Vec<Vec<u8>> { if p.is_dir() { tree(p).into_values().flatten().collect() } else { fs::read(p).into_iter().collect() } };
        match r.next(10) {
            0..=4 if !p.is_dir() && fs::create_dir_all(p.parent().unwrap()).is_ok() => {
                let old = fs::read(&p).ok();
                alive.retain(|x| Some(x) != old.as_ref());
                alive.push(format!("{seed}-{step}").into_bytes());
                fs::write(&p, alive.last().unwrap()).unwrap();
            }
            5 | 6 => {
                let gone = under(&p);
                alive.retain(|x| !gone.contains(x));
                let _ = if p.is_dir() { fs::remove_dir_all(&p) } else { fs::remove_file(&p) };
            }
            7 | 8 => {
                let mut to = root.clone();
                if r.next(2) == 0 {
                    to.push(&at[i][0]);
                }
                to.push(names[r.next(names.len())]);
                if !to.exists() && !to.starts_with(&p) {
                    let _ = fs::rename(&p, &to);
                }
            }
            // Zmiana nazwy samego udostępnionego folderu; nadrzędny zabiera zagnieżdżony.
            9 => {
                let k = r.next(at[i].len());
                let old = at[i][k].clone();
                moves += 1;
                let new = format!("folder{moves}");
                // Przed zmianą nazwy wyślij, co jest: inaczej to usunięcie niewysłanych jeszcze plików.
                sync(&mut c[i].0, "przed zmianą nazwy");
                if !old.contains('/') && fs::rename(root.join(&old), root.join(&new)).is_ok() {
                    for x in at[i].iter_mut().filter(|x| **x == old || x.starts_with(&format!("{old}/"))) {
                        *x = format!("{new}{}", &x[old.len()..]);
                    }
                    sync(&mut c[i].0, "po zmianie nazwy");
                }
            }
            _ => {}
        }
        if step % 15 == 14 {
            std::thread::scope(|s| {
                for (x, _) in &mut c {
                    s.spawn(move || {
                        x.sync().unwrap_or_else(|e| panic!("seed {seed}, krok {step}: {e:#}"));
                    });
                }
            });
        } else if r.next(4) == 0 {
            let k = r.next(3);
            if k == 2 && r.next(2) == 0 {
                // Cyd kasuje coś w folderze tylko do odczytu; ma wrócić.
                let path = e.shares(2).iter().find(|s| s["perms"] == 3).unwrap()["path"].as_str().unwrap().to_string();
                let inside = fs::read_dir(c[2].1.join(path)).into_iter().flatten().flatten().next();
                let _ = inside.map(|x| if x.path().is_dir() { fs::remove_dir_all(x.path()) } else { fs::remove_file(x.path()) });
            }
            sync(&mut c[k].0, "w trakcie");
        }
    }
    for _ in 0..4 {
        c.iter_mut().for_each(|x| sync(&mut x.0, "na koniec"));
    }
    assert_eq!((e.shares(0).len(), e.shares(1).len(), e.shares(2).len()), (3, 2, 2), "seed {seed}: udostępnienia przetrwały");
    let path = |u: usize, id: &Value| e.shares(u).iter().find(|s| s["id"] == *id).map(|s| c[u].1.join(s["path"].as_str().unwrap()));
    for s in (0..3).flat_map(|u| e.shares(u)).filter(|s| s["mine"] == true) {
        let mut all = (0..3).filter_map(|u| path(u, &s["id"])).map(|p| tree(&p));
        let first = all.next().unwrap();
        assert!(all.all(|t| t == first), "seed {seed}: {s}");
    }
    let everything: Vec<Vec<u8>> = c.iter().flat_map(|x| tree(&x.1).into_values().flatten()).collect();
    for a in &alive {
        assert!(everything.contains(a), "seed {seed}: zginęło {}", String::from_utf8_lossy(a));
    }
    // Zajęte miejsce po opróżnieniu koszy to dokładnie własne pliki.
    for u in 0..3 {
        e.users[u].post("/api/empty_trash", json!({ "path": "" }));
        let theirs: Vec<String> = e.shares(u).iter().filter(|s| s["mine"] == false).map(|s| s["path"].as_str().unwrap().to_string() + "/").collect();
        let own: usize = tree(&c[u].1).iter().filter(|f| !theirs.iter().any(|t| f.0.starts_with(t))).filter_map(|f| f.1.as_ref()).map(Vec::len).sum();
        assert_eq!(e.used(u), own as u64, "seed {seed}: miejsce, konto {u}");
        assert!(c[u].0.pending().is_empty(), "seed {seed}");
    }
}

#[test]
fn chaos_few() {
    (0..6).for_each(chaos);
}

/// Szerszy przebieg na żądanie: BROC_SEED=1000 cargo test chaos_many -- --ignored
#[test]
#[ignore]
fn chaos_many() {
    let from: u64 = std::env::var("BROC_SEED").map_or(1000, |s| s.parse().unwrap());
    (from..from + 40).for_each(chaos);
}
