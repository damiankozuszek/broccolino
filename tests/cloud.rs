//! Dysk wirtualny. Pliki czyta i zmienia osobny proces, bo tylko dla cudzych programów
//! system pobiera treść sam; tak samo jak dla Eksploratora i Worda.
#![cfg(windows)]
use broccolino::client::{init, init_virtual, leave_virtual, set_keep_all, Client, Config, Stats};
use broccolino::server::{Keep, Server};
use std::collections::BTreeMap;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use tempfile::TempDir;

const ONLINE_ONLY: u32 = 0x40_0000;
type Tree = BTreeMap<String, Option<[u8; 32]>>;

struct Env {
    roots: Vec<PathBuf>,
    dir: TempDir,
    addr: String,
    key: [u8; 32],
}

impl Env {
    fn new() -> Env {
        let dir = tempfile::tempdir().unwrap();
        let s = Server::bind(&dir.path().join("server"), "127.0.0.1:0", Keep::default()).unwrap();
        let (addr, key) = (s.addr().to_string(), s.key());
        std::thread::spawn(move || s.run());
        Env { roots: vec![], dir, addr, key }
    }
    fn client(&mut self, n: &str, cloud: bool) -> (Client, PathBuf) {
        let root = self.dir.path().join(n);
        fs::create_dir_all(&root).unwrap();
        let cfg = Config { server: self.addr.clone(), remote: "/".into(), device: n.into(), key: self.key.into() };
        if cloud {
            init_virtual(&root, &cfg, false).unwrap();
            self.roots.push(root.clone());
        } else {
            init(&root, &cfg).unwrap();
        }
        (Client::open(&root).unwrap(), root)
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        for r in &self.roots {
            if let Err(e) = leave_virtual(r) {
                eprintln!("nie odłączono {}: {e:#}", r.display());
            }
        }
    }
}

/// Uruchamia polecenie w osobnym procesie.
fn other(what: &str, p: &Path) -> Result<Vec<u8>, String> {
    let out = tempfile::NamedTempFile::new().unwrap();
    let o = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "other_process", "--ignored", "--nocapture"])
        .envs([("CO", what.as_ref()), ("PLIK", p.as_os_str()), ("WYNIK", out.path().as_os_str())])
        .output()
        .unwrap();
    if o.status.success() { Ok(fs::read(out.path()).unwrap()) } else { Err(String::from_utf8_lossy(&o.stderr).into()) }
}

#[test]
#[ignore = "uruchamiany przez inne testy"]
fn other_process() {
    let Some(p) = std::env::var_os("PLIK").map(PathBuf::from) else { return };
    let out = std::env::var_os("WYNIK").unwrap();
    match std::env::var("CO").unwrap().split_once(':').unwrap() {
        ("czytaj", _) => fs::write(out, fs::read(p).unwrap()).unwrap(),
        ("koniec", n) => {
            let mut f = fs::File::open(p).unwrap();
            std::io::Seek::seek(&mut f, std::io::SeekFrom::End(-n.parse::<i64>().unwrap())).unwrap();
            let mut b = Vec::new();
            std::io::Read::read_to_end(&mut f, &mut b).unwrap();
            fs::write(out, b).unwrap();
        }
        ("dopisz", t) => {
            let mut f = fs::File::options().append(true).open(p).unwrap();
            // Windows odrzuca pierwsze dopisanie do pliku, którego treść dopiero przy nim pobiera.
            if let Err(e) = std::io::Write::write_all(&mut f, t.as_bytes()) {
                assert_eq!(e.raw_os_error(), Some(1450));
                std::io::Write::write_all(&mut f, t.as_bytes()).unwrap();
            }
        }
        ("zapisz", t) => fs::write(p, t).unwrap(),
        ("drzewo", _) => fs::write(out, serde_json::to_vec(&tree(&p)).unwrap()).unwrap(),
        x => panic!("{x:?}"),
    }
}

/// Ścieżka -> skrót treści (None dla katalogu).
fn tree(root: &Path) -> Tree {
    fn go(root: &Path, d: &Path, out: &mut Tree) {
        for e in fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            let rel = p.strip_prefix(root).unwrap().to_str().unwrap().replace('\\', "/");
            if rel == ".broccolino" {
                continue;
            }
            if p.is_dir() {
                out.insert(rel, None);
                go(root, &p, out);
            } else {
                out.insert(rel, Some(*blake3::hash(&fs::read(&p).unwrap()).as_bytes()));
            }
        }
    }
    let mut out = Tree::new();
    go(root, root, &mut out);
    out
}
fn seen(root: &Path) -> Tree {
    serde_json::from_slice(&other("drzewo:", root).unwrap()).unwrap()
}
fn online(p: &Path) -> bool {
    fs::symlink_metadata(p).unwrap().file_attributes() & ONLINE_ONLY != 0
}
/// Po odczycie Windows zdejmuje oznaczenie z pliku z opóźnieniem kilkudziesięciu milisekund.
fn on_disk(p: &Path) -> bool {
    let start = Instant::now();
    while online(p) && start.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(5));
    }
    !online(p)
}
fn attrib(arg: &str, p: &Path) {
    assert!(Command::new("attrib").arg(arg).arg(p).status().unwrap().success());
}
fn bytes(seed: u64, n: usize) -> Vec<u8> {
    let mut v = vec![0; n];
    blake3::Hasher::new().update(&seed.to_le_bytes()).finalize_xof().fill(&mut v);
    v
}
/// Synchronizuje, aż pobiorą się pliki wybrane „na stałe”.
fn settle(c: &mut Client) -> Stats {
    let s = c.sync().unwrap();
    let start = Instant::now();
    while c.filling() > 0 {
        assert!(start.elapsed() < Duration::from_secs(30));
        std::thread::sleep(Duration::from_millis(5));
    }
    s
}

#[test]
fn files_arrive_when_opened() {
    let mut e = Env::new();
    let ((mut a, ra), (mut b, rb)) = (e.client("a", false), e.client("b", true));
    let big = bytes(1, 200_000_000);
    fs::create_dir_all(ra.join("Zdjęcia/2026")).unwrap();
    fs::create_dir(ra.join("pusty")).unwrap();
    fs::write(ra.join("Zdjęcia/2026/film.bin"), &big).unwrap();
    fs::write(ra.join("notatka.txt"), "żółć").unwrap();
    fs::write(ra.join("zero"), "").unwrap();
    a.sync().unwrap();
    let s = b.sync().unwrap();
    assert_eq!((s.downloaded_files, s.bytes_down), (3, 0), "{s:?}");
    let film = rb.join("Zdjęcia/2026/film.bin");
    for p in ["Zdjęcia/2026/film.bin", "notatka.txt"] {
        let (x, y) = (fs::metadata(ra.join(p)).unwrap(), fs::metadata(rb.join(p)).unwrap());
        assert_eq!((x.len(), x.modified().unwrap()), (y.len(), y.modified().unwrap()));
        assert!(online(&rb.join(p)));
    }
    // Program czyta koniec dużego pliku, a potem całość.
    let start = Instant::now();
    assert_eq!(other("koniec:100", &film).unwrap(), &big[big.len() - 100..]);
    println!("koniec 200 MB: {:?}", start.elapsed());
    let start = Instant::now();
    assert!(other("czytaj:", &film).unwrap() == big);
    println!("całe 200 MB: {:?}", start.elapsed());
    assert_eq!(tree(&ra), seen(&rb));
    assert!(on_disk(&film));
    // Samo pobranie treści to nie zmiana.
    assert_eq!(b.sync().unwrap(), Stats::default());
    assert_eq!(a.sync().unwrap(), Stats::default());
}

/// Pliki o różnych rozmiarach w jednym folderze: ich opisy mają różną długość.
#[test]
fn mixed_sizes_in_one_folder() {
    let mut e = Env::new();
    let ((mut a, ra), (mut b, rb)) = (e.client("a", false), e.client("b", true));
    fs::create_dir(ra.join("d")).unwrap();
    for i in 0..60 {
        let n = [10, 5_000, 6_000_000, 300, 1_500_000, 100_000, 3_000_000][i as usize % 7];
        fs::write(ra.join(format!("{i:02}")), bytes(i % 20, n)).unwrap();
        fs::write(ra.join(format!("d/{i:02}")), bytes(i, n)).unwrap();
    }
    a.sync().unwrap();
    assert_eq!(b.sync().unwrap().downloaded_files, 120);
    assert!(b.pending().is_empty());
    assert_eq!(tree(&ra), seen(&rb));
    assert_eq!(b.sync().unwrap(), Stats::default());
}

/// Jeden program zamyka duży plik w trakcie pobierania, a drugi właśnie go otwiera.
#[test]
fn abandoned_download_does_not_hurt_others() {
    let mut e = Env::new();
    let ((mut a, ra), (mut b, rb)) = (e.client("a", false), e.client("b", true));
    for i in 0..6 {
        fs::write(ra.join(format!("{i}")), bytes(i, 50_000_000)).unwrap();
    }
    a.sync().unwrap();
    b.sync().unwrap();
    for i in 0..6 {
        let p = rb.join(format!("{i}"));
        let q = p.clone();
        let first = std::thread::spawn(move || other("koniec:100", &q).unwrap());
        std::thread::sleep(Duration::from_millis(i * 15));
        assert!(other("czytaj:", &p).unwrap() == bytes(i, 50_000_000));
        assert_eq!(first.join().unwrap().len(), 100);
    }
}

#[test]
fn changes_travel_both_ways() {
    let mut e = Env::new();
    let ((mut a, ra), (mut b, rb)) = (e.client("a", false), e.client("b", true));
    for i in 0..20 {
        fs::create_dir_all(ra.join(format!("d{}", i % 3))).unwrap();
        fs::write(ra.join(format!("d{}/{i}.bin", i % 3)), bytes(i, 100_000)).unwrap();
    }
    a.sync().unwrap();
    b.sync().unwrap();
    // Dopisanie do pliku, którego nie ma na dysku; nadpisanie; nowy plik; przenosiny; usunięcie.
    other("dopisz:koniec", &rb.join("d0/0.bin")).unwrap();
    other("zapisz:krótko", &rb.join("d0/3.bin")).unwrap();
    other("zapisz:nowy", &rb.join("d1/nowy.txt")).unwrap();
    fs::rename(rb.join("d2"), rb.join("d1/przeniesiony")).unwrap();
    fs::rename(rb.join("d0/6.bin"), rb.join("d0/szósty.bin")).unwrap();
    fs::remove_file(rb.join("d0/9.bin")).unwrap();
    let s = b.sync().unwrap();
    assert!(s.bytes_up < 101_000 && s.conflicts == 0 && b.pending().is_empty(), "{s:?} {:?}", b.pending());
    assert!(online(&rb.join("d1/przeniesiony/2.bin")) && online(&rb.join("d0/szósty.bin")));
    a.sync().unwrap();
    let t = tree(&ra);
    assert_eq!(t["d0/0.bin"], Some(*blake3::hash(&[bytes(0, 100_000), b"koniec".to_vec()].concat()).as_bytes()));
    assert_eq!(t, seen(&rb));

    // Pobrany plik dostaje nową treść od razu, a niepobrany tylko nowy opis.
    fs::write(ra.join("d0/0.bin"), "nowa wersja").unwrap();
    fs::write(ra.join("d1/1.bin"), "też nowa").unwrap();
    a.sync().unwrap();
    let (mut c, rc) = e.client("c", true);
    c.sync().unwrap();
    other("czytaj:", &rc.join("d0/0.bin")).unwrap();
    fs::write(ra.join("d0/0.bin"), "jeszcze nowsza").unwrap();
    fs::write(ra.join("d1/1.bin"), "też nowsza").unwrap();
    a.sync().unwrap();
    c.sync().unwrap();
    assert!(!online(&rc.join("d0/0.bin")) && online(&rc.join("d1/1.bin")));
    b.sync().unwrap();
    assert_eq!((tree(&ra), tree(&ra)), (seen(&rb), seen(&rc)));

    // Edycja tego samego pliku po obu stronach zostawia obie wersje.
    fs::write(ra.join("d0/0.bin"), "wersja a").unwrap();
    other("zapisz:wersja c", &rc.join("d0/0.bin")).unwrap();
    a.sync().unwrap();
    assert_eq!(c.sync().unwrap().conflicts, 1);
    a.sync().unwrap();
    assert_eq!(tree(&ra), seen(&rc));
    assert_eq!(tree(&ra).keys().filter(|k| k.contains("konflikt")).count(), 1);
}

#[test]
fn explorer_menu_decides_what_stays() {
    let mut e = Env::new();
    let ((mut a, ra), (mut b, rb)) = (e.client("a", false), e.client("b", true));
    fs::create_dir(ra.join("Umowy")).unwrap();
    for i in 0..30 {
        fs::write(ra.join(format!("Umowy/{i}.txt")), bytes(i, 50_000)).unwrap();
    }
    fs::write(ra.join("inny.txt"), "x").unwrap();
    a.sync().unwrap();
    b.sync().unwrap();
    // „Zawsze zachowuj na tym urządzeniu” na folderze: Eksplorator oznacza też całą zawartość.
    attrib("+p", &rb.join("Umowy"));
    (0..30).for_each(|i| attrib("+p", &rb.join(format!("Umowy/{i}.txt"))));
    settle(&mut b);
    (0..30).for_each(|i| assert!(!online(&rb.join(format!("Umowy/{i}.txt")))));
    assert!(online(&rb.join("inny.txt")));
    // Nowy i zmieniony plik w takim folderze też jest od razu lokalnie.
    fs::write(ra.join("Umowy/nowa.txt"), "nowa").unwrap();
    fs::write(ra.join("Umowy/1.txt"), "zmieniona").unwrap();
    a.sync().unwrap();
    settle(&mut b);
    assert_eq!(fs::read(rb.join("Umowy/nowa.txt")).unwrap(), b"nowa");
    assert_eq!(fs::read(rb.join("Umowy/1.txt")).unwrap(), b"zmieniona");
    // „Zwolnij miejsce”: treść znika z dysku, ale plik zostaje i nadal da się go otworzyć.
    let p = rb.join("Umowy/1.txt");
    attrib("-p", &p);
    attrib("+u", &p);
    settle(&mut b);
    assert!(online(&p));
    assert_eq!(other("czytaj:", &p).unwrap(), b"zmieniona");
    settle(&mut b);
    assert!(on_disk(&p), "otwarty plik ma zostać na dysku");
    // Niewysłanej zmiany nie wolno się pozbyć.
    other("zapisz:niewysłane", &p).unwrap();
    attrib("+u", &p);
    settle(&mut b);
    settle(&mut b);
    a.sync().unwrap();
    assert_eq!(fs::read_to_string(ra.join("Umowy/1.txt")).unwrap(), "niewysłane");
    assert_eq!(tree(&ra), seen(&rb));
}

/// Dwa dyski wirtualne i zwykły folder zmieniają losowo to samo drzewo.
fn chaos(seed: u64) {
    let mut e = Env::new();
    let mut v = [e.client("a", true), e.client("b", true), e.client("c", false)];
    let mut x = seed;
    let mut next = |n: usize| {
        x = u64::from_le_bytes(blake3::hash(&x.to_le_bytes()).as_bytes()[..8].try_into().unwrap());
        x as usize % n
    };
    for step in 0..60 {
        let (c, root) = &mut v[next(3)];
        let name = |a: usize, b: usize| format!("{}{b}", ["", "k1/", "k1/k2/", "k3/"][a]);
        let (p, q) = (root.join(name(next(4), next(6))), root.join(name(next(4), next(6))));
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::create_dir_all(q.parent().unwrap()).unwrap();
        match next(9) {
            0 | 1 => drop(fs::write(&p, bytes(next(1 << 30) as u64, next(300_000)))),
            2 if p.is_file() => drop(other(&format!("dopisz:{step}"), &p).unwrap()),
            3 => drop(fs::rename(&p, &q)),
            4 => drop(fs::remove_file(&p)),
            5 if p.is_file() => drop(other("czytaj:", &p).unwrap()),
            6 if p.is_file() => attrib(["+p", "-p"][next(2)], &p),
            7 if p.is_file() => ["-p", "+u"].iter().for_each(|a| attrib(a, &p)),
            _ => drop(c.sync().unwrap()),
        }
    }
    // Kolejne okrążenia, aż wszystkie strony przestaną cokolwiek zmieniać.
    for round in 0.. {
        assert!(round < 20, "ziarno {seed}: brak zbieżności");
        let quiet = v.iter_mut().map(|(c, _)| settle(c) == Stats::default() && c.pending().is_empty()).fold(true, |a, b| a & b);
        if quiet {
            break;
        }
    }
    let t: Vec<Tree> = v.iter().map(|(_, r)| seen(r)).collect();
    assert!(t[0] == t[2] && t[1] == t[2], "ziarno {seed}: {:#?}", t.iter().map(|t| t.keys().collect::<Vec<_>>()).collect::<Vec<_>>());
    drop(v);
}

#[test]
fn chaos_few() {
    (1..=4).for_each(chaos);
}

#[test]
#[ignore = "długi: cargo test --release --test cloud chaos_many -- --ignored"]
fn chaos_many() {
    // Zwykłe wątki: silnik sam używa puli rayon i nie może w niej czekać na inne scenariusze.
    let next = std::sync::atomic::AtomicU64::new(100);
    std::thread::scope(|s| {
        for _ in 0..6 {
            s.spawn(|| loop {
                match next.fetch_add(1, std::sync::atomic::Ordering::Relaxed) {
                    n if n < 160 => chaos(n),
                    _ => return,
                }
            });
        }
    });
}

/// „Trzymaj wszystko na tym komputerze”: także to, co pojawi się później w głównym folderze.
#[test]
fn keep_everything_here() {
    let mut e = Env::new();
    let ((mut a, ra), (mut b, rb)) = (e.client("a", false), e.client("b", true));
    fs::create_dir(ra.join("d")).unwrap();
    for n in ["x", "y", "d/z"] {
        fs::write(ra.join(n), bytes(1, 60_000)).unwrap();
    }
    a.sync().unwrap();
    b.sync().unwrap();
    assert!(online(&rb.join("x")) && online(&rb.join("d/z")));
    set_keep_all(&rb, true).unwrap();
    settle(&mut b);
    for n in ["x", "y", "d/z"] {
        assert!(!online(&rb.join(n)), "{n}");
    }
    // Wyjątek wybrany w menu Eksploratora zostaje wyjątkiem, a nowe rzeczy pobierają się same.
    attrib("+u", &rb.join("y"));
    attrib("+u", &rb.join("d"));
    attrib("+u", &rb.join("d/z"));
    settle(&mut b);
    fs::create_dir(ra.join("nowy")).unwrap();
    fs::write(ra.join("nowy/n"), bytes(2, 60_000)).unwrap();
    fs::write(ra.join("d/n"), bytes(3, 60_000)).unwrap();
    a.sync().unwrap();
    settle(&mut b);
    settle(&mut b);
    assert!(online(&rb.join("y")) && online(&rb.join("d/z")) && online(&rb.join("d/n")));
    assert!(!online(&rb.join("nowy/n")) && !online(&rb.join("x")));
    // Wyłączenie niczego nie usuwa z dysku; kolejne nowości są już tylko na serwerze.
    set_keep_all(&rb, false).unwrap();
    fs::write(ra.join("późny"), bytes(4, 60_000)).unwrap();
    a.sync().unwrap();
    settle(&mut b);
    assert!(!online(&rb.join("x")) && online(&rb.join("późny")));
    assert_eq!(tree(&ra), seen(&rb));
}

#[test]
fn restart_offline_and_leaving() {
    let mut e = Env::new();
    let ((mut a, ra), (mut b, rb)) = (e.client("a", false), e.client("b", true));
    fs::create_dir(ra.join("d")).unwrap();
    fs::write(ra.join("d/a.txt"), "aaa").unwrap();
    fs::write(ra.join("d/b.txt"), "bbb").unwrap();
    a.sync().unwrap();
    b.sync().unwrap();
    assert_eq!(other("czytaj:", &rb.join("d/a.txt")).unwrap(), b"aaa");
    drop(b);
    // Program nie działa: pobrany plik się otwiera, niepobrany zgłasza błąd zamiast wisieć.
    assert_eq!(other("czytaj:", &rb.join("d/a.txt")).unwrap(), b"aaa");
    let start = Instant::now();
    assert!(other("czytaj:", &rb.join("d/b.txt")).is_err());
    assert!(start.elapsed() < Duration::from_secs(10), "{:?}", start.elapsed());
    fs::rename(rb.join("d/b.txt"), rb.join("b2.txt")).unwrap();
    let mut b = Client::open(&rb).unwrap();
    assert_eq!(b.sync().unwrap().bytes_up, 0);
    assert_eq!(other("czytaj:", &rb.join("b2.txt")).unwrap(), b"bbb");
    fs::write(ra.join("c.txt"), "ccc").unwrap();
    a.sync().unwrap();
    b.sync().unwrap();
    drop(b);
    // Odłączenie zostawia to, co jest na dysku, i niczego nie kasuje na serwerze.
    leave_virtual(&rb).unwrap();
    e.roots.clear();
    assert_eq!(tree(&rb).keys().collect::<Vec<_>>(), ["b2.txt", "d", "d/a.txt"]);
    a.sync().unwrap();
    assert_eq!(tree(&ra).len(), 4);
}

/// Odłączanie przerwane w połowie, np. zanikiem prądu, nie może skasować plików na serwerze.
#[test]
fn interrupted_leaving_is_harmless() {
    let mut e = Env::new();
    let ((mut a, ra), (mut b, rb)) = (e.client("a", false), e.client("b", true));
    (0..10).for_each(|i| fs::write(ra.join(format!("{i}.txt")), "treść").unwrap());
    a.sync().unwrap();
    b.sync().unwrap();
    other("czytaj:", &rb.join("9.txt")).unwrap();
    drop(b);
    let db = rusqlite::Connection::open(rb.join(".broccolino/state.db")).unwrap();
    db.execute("INSERT INTO kv(k, v) VALUES('leaving', x'31')", []).unwrap();
    drop(db);
    (0..5).for_each(|i| fs::remove_file(rb.join(format!("{i}.txt"))).unwrap());
    assert!(Client::open(&rb).is_err());
    // Ponowne połączenie samo kończy odłączanie i zaczyna od nowa.
    let (mut b, _) = e.client("b", true);
    b.sync().unwrap();
    a.sync().unwrap();
    assert_eq!(tree(&ra).len(), 10);
    assert_eq!(tree(&ra), seen(&rb));
}

/// Plik przytrzymany przez inny program opóźnia odłączenie albo je przerywa, ale nie na stałe.
#[test]
fn leaving_survives_a_busy_file() {
    use std::os::windows::fs::OpenOptionsExt;
    let mut e = Env::new();
    let ((mut a, ra), (mut b, rb)) = (e.client("a", false), e.client("b", true));
    fs::write(ra.join("x"), "x").unwrap();
    a.sync().unwrap();
    b.sync().unwrap();
    drop(b);
    fs::write(rb.join(".broccolino/zajety"), "").unwrap();
    let hold = || fs::OpenOptions::new().read(true).share_mode(0).open(rb.join(".broccolino/zajety")).unwrap();
    let h = hold();
    assert!(leave_virtual(&rb).is_err());
    assert!(Client::open(&rb).is_err());
    let t = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(1));
        drop(h);
    });
    leave_virtual(&rb).unwrap();
    t.join().unwrap();
    e.roots.clear();
    assert!(!rb.join(".broccolino").exists());
    a.sync().unwrap();
    assert!(ra.join("x").exists());
}

/// Wpis po lewej stronie Eksploratora znika razem z odłączeniem dysku.
#[test]
fn explorer_entry_comes_and_goes() {
    let e = Env::new();
    let root = e.dir.path().join("Broccolino-test");
    fs::create_dir(&root).unwrap();
    // Na serwerze GitHuba folder tymczasowy ma skróconą nazwę, a w rejestrze jest pełna.
    let root = PathBuf::from(fs::canonicalize(&root).unwrap().to_str().unwrap().trim_start_matches(r"\\?\"));
    let cfg = Config { server: e.addr.clone(), remote: "/".into(), device: "x".into(), key: e.key.into() };
    let listed = || {
        let key = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\SyncRootManager";
        let o = Command::new("reg").args(["query", key, "/s", "/f"]).arg(&root).output().unwrap();
        String::from_utf8_lossy(&o.stdout).contains("Broccolino-test")
    };
    init_virtual(&root, &cfg, true).unwrap();
    assert!(listed());
    drop(Client::open(&root).unwrap());
    leave_virtual(&root).unwrap();
    assert!(!listed());
}
