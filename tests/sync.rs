use broccolino::client::{init, Client, Config, Stats};
use broccolino::client::remote::Remote;
use broccolino::server::{Keep, Server};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tempfile::TempDir;

struct Env {
    dir: TempDir,
    addr: String,
    key: [u8; 32],
}

impl Env {
    fn new() -> Env {
        Env::keeping(Keep::default())
    }
    /// Serwer, który niemal od razu zapomina i bez przerwy odzyskuje miejsce.
    fn forgetful() -> Env {
        let s = Duration::from_secs(2);
        Env::keeping(Keep { deleted: s, versions: s, uploads: s, interval: Duration::from_millis(30), pack_size: 100_000 })
    }
    fn keeping(keep: Keep) -> Env {
        let dir = tempfile::tempdir().unwrap();
        let s = Server::bind(&dir.path().join("server"), "127.0.0.1:0", keep).unwrap();
        let (addr, key) = (s.addr().to_string(), s.key());
        std::thread::spawn(move || s.run());
        Env { dir, addr, key }
    }
    fn root(&self, n: &str) -> PathBuf {
        self.dir.path().join(n)
    }
    fn client(&self, n: &str) -> (Client, PathBuf) {
        self.client_at(n, "")
    }
    /// Klient połączony z wybranym folderem na serwerze.
    fn client_at(&self, n: &str, remote: &str) -> (Client, PathBuf) {
        let root = self.root(n);
        fs::create_dir_all(&root).unwrap();
        let cfg = Config { server: self.addr.clone(), remote: remote.into(), device: n.into(), key: self.key.into() };
        init(&root, &cfg).unwrap();
        (Client::open(&root).unwrap(), root)
    }
}

/// Ścieżka -> treść (None dla katalogu).
fn tree(root: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    fn go(root: &Path, d: &Path, out: &mut BTreeMap<String, Option<Vec<u8>>>) {
        // `watch` może właśnie przenosić ten folder; niepełne drzewo i tak nie będzie równe.
        let Ok(items) = fs::read_dir(d) else { return };
        for e in items.flatten() {
            let p = e.path();
            let rel = p.strip_prefix(root).unwrap().to_str().unwrap().replace('\\', "/");
            if rel == ".broccolino" {
                continue;
            }
            if p.is_dir() {
                out.insert(rel, None);
                go(root, &p, out);
            } else {
                out.insert(rel, fs::read(&p).ok());
            }
        }
    }
    let mut out = BTreeMap::new();
    go(root, root, &mut out);
    out
}

struct Rng(u64);
impl Rng {
    fn next(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % n
    }
    fn bytes(&mut self, n: usize) -> Vec<u8> {
        let mut v = vec![0; n];
        blake3::Hasher::new().update(&self.next(1 << 40).to_le_bytes()).finalize_xof().fill(&mut v);
        v
    }
}

#[test]
fn roundtrip_delta_and_rename() {
    let e = Env::new();
    let ((mut a, ra), (mut b, rb)) = (e.client("a"), e.client("b"));
    let mut big = Rng(1).bytes(30 << 20);
    fs::create_dir_all(ra.join("zdjęcia/2026")).unwrap();
    fs::create_dir(ra.join("pusty")).unwrap();
    fs::write(ra.join("zdjęcia/2026/duży.bin"), &big).unwrap();
    fs::write(ra.join("notatka.txt"), "żółć").unwrap();
    fs::write(ra.join("zero"), "").unwrap();
    a.sync().unwrap();
    b.sync().unwrap();
    assert_eq!(tree(&ra), tree(&rb));
    let mt = |r: &Path| fs::metadata(r.join("notatka.txt")).unwrap().modified().unwrap();
    assert_eq!(mt(&ra), mt(&rb));
    assert_eq!(a.sync().unwrap(), Default::default());
    assert_eq!(b.sync().unwrap(), Default::default());

    // Wstawka w środku dużego pliku przesyła tylko okolicę zmiany.
    big.splice(15 << 20..15 << 20, *b"wstawka");
    fs::write(ra.join("zdjęcia/2026/duży.bin"), &big).unwrap();
    let up = a.sync().unwrap();
    let down = b.sync().unwrap();
    assert!(up.bytes_up > 0 && up.bytes_up <= 12 << 20, "{up:?}");
    assert_eq!(up.bytes_up, down.bytes_down);
    assert_eq!(tree(&ra), tree(&rb));

    // Zmiana nazwy katalogu nie przesyła żadnej treści.
    fs::rename(ra.join("zdjęcia"), ra.join("foto")).unwrap();
    let up = a.sync().unwrap();
    let down = b.sync().unwrap();
    assert_eq!((up.bytes_up, up.bytes_read, down.bytes_down), (0, 0, 0));
    assert_eq!(tree(&ra), tree(&rb));
    assert!(!rb.join("zdjęcia").exists());
}

#[test]
fn move_detection_is_not_fooled() {
    let e = Env::new();
    let ((mut a, ra), (mut b, rb)) = (e.client("a"), e.client("b"));
    fs::write(ra.join("stary"), "AAAA").unwrap();
    a.sync().unwrap();
    b.sync().unwrap();
    // Przenosiny zapamiętane po pobraniu działają tak samo jak po wysłaniu.
    fs::rename(rb.join("stary"), rb.join("inny")).unwrap();
    assert_eq!(b.sync().unwrap().bytes_read, 0);
    a.sync().unwrap();
    // Inny plik o tym samym rozmiarze i czasie to nie przenosiny.
    let time = fs::metadata(ra.join("inny")).unwrap().modified().unwrap();
    fs::write(ra.join("nowy"), "BBBB").unwrap();
    fs::File::options().write(true).open(ra.join("nowy")).unwrap().set_modified(time).unwrap();
    fs::remove_file(ra.join("inny")).unwrap();
    assert_eq!(a.sync().unwrap().bytes_read, 4);
    b.sync().unwrap();
    assert_eq!(tree(&rb)["nowy"].as_deref(), Some(&b"BBBB"[..]));
    // Przeniesiony i zmieniony plik trzeba przeczytać.
    fs::rename(ra.join("nowy"), ra.join("x")).unwrap();
    fs::write(ra.join("x"), "CCCCC").unwrap();
    a.sync().unwrap();
    b.sync().unwrap();
    assert_eq!(tree(&ra), tree(&rb));
}

#[test]
fn upload_stops_cleanly_when_server_dies() {
    // Pośrednik, który zrywa połączenia po kilku MB, gdy kolejka jest pełna.
    let e = Env::new();
    let (mut a, ra) = e.client("a");
    fs::write(ra.join("duży"), Rng(3).bytes(120 << 20)).unwrap();
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let (proxy, target) = (l.local_addr().unwrap().to_string(), e.addr.clone());
    std::thread::spawn(move || {
        for s in l.incoming() {
            let (mut s, mut t) = (s.unwrap(), std::net::TcpStream::connect(&target).unwrap());
            let (mut s2, mut t2) = (s.try_clone().unwrap(), t.try_clone().unwrap());
            std::thread::spawn(move || std::io::copy(&mut t2, &mut s2));
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut std::io::Read::take(&mut s, 9 << 20), &mut t);
                let _ = (s.shutdown(std::net::Shutdown::Both), t.shutdown(std::net::Shutdown::Both));
            });
        }
    });
    drop(a);
    let set = |addr: &str| {
        let db = rusqlite::Connection::open(ra.join(".broccolino/state.db")).unwrap();
        db.execute("UPDATE kv SET v=? WHERE k='server'", [addr.as_bytes()]).unwrap();
    };
    set(&proxy);
    a = Client::open(&ra).unwrap();
    assert!(a.sync().is_err());
    drop(a);
    set(&e.addr);
    a = Client::open(&ra).unwrap();
    let s = a.sync().unwrap();
    assert!(s.bytes_up < 120 << 20, "wznowienie nie wysyła wszystkiego od nowa");
    let (mut b, rb) = e.client("b");
    b.sync().unwrap();
    assert!(tree(&ra) == tree(&rb));
}

#[test]
fn case_only_rename() {
    let e = Env::new();
    let ((mut a, ra), (mut b, rb)) = (e.client("a"), e.client("b"));
    fs::create_dir(ra.join("Dir")).unwrap();
    fs::write(ra.join("Dir/Plik.txt"), "x").unwrap();
    a.sync().unwrap();
    b.sync().unwrap();
    fs::rename(ra.join("Dir/Plik.txt"), ra.join("Dir/plik.txt")).unwrap();
    fs::rename(ra.join("Dir"), ra.join("dir")).unwrap();
    a.sync().unwrap();
    b.sync().unwrap();
    let want: Vec<_> = ["dir", "dir/plik.txt"].map(String::from).into();
    assert_eq!(tree(&ra).into_keys().collect::<Vec<_>>(), want);
    assert_eq!(tree(&rb).into_keys().collect::<Vec<_>>(), want);
    assert_eq!(b.sync().unwrap(), Default::default());
}

#[test]
fn conflicts_keep_both_versions() {
    let e = Env::new();
    let ((mut a, ra), (mut b, rb)) = (e.client("a"), e.client("b"));
    fs::write(ra.join("f.txt"), "baza").unwrap();
    fs::write(ra.join("g.txt"), "baza").unwrap();
    // identyczne pliki istniejące po obu stronach nie są konfliktem
    fs::write(rb.join("g.txt"), "baza").unwrap();
    a.sync().unwrap();
    let s = b.sync().unwrap();
    assert_eq!((s.conflicts, s.downloaded_files), (0, 1));

    fs::write(ra.join("f.txt"), "wersja A").unwrap();
    fs::write(rb.join("f.txt"), "wersja B!").unwrap();
    fs::remove_file(ra.join("g.txt")).unwrap();
    fs::write(rb.join("g.txt"), "edytowane").unwrap();
    a.sync().unwrap();
    assert_eq!(b.sync().unwrap().conflicts, 1);
    a.sync().unwrap();
    let t = tree(&ra);
    assert_eq!(t, tree(&rb));
    assert_eq!(t["f.txt"].as_deref(), Some(&b"wersja A"[..]));
    assert_eq!(t["g.txt"].as_deref(), Some(&b"edytowane"[..]), "edycja wygrywa z usunięciem");
    assert_eq!(t.len(), 3);
    assert!(t.iter().any(|(p, c)| p.contains("konflikt b") && c.as_deref() == Some(b"wersja B!")));
}

#[test]
fn file_versus_directory() {
    let e = Env::new();
    let ((mut a, ra), (mut b, rb)) = (e.client("a"), e.client("b"));
    fs::write(ra.join("x"), "plik").unwrap();
    fs::create_dir(rb.join("x")).unwrap();
    fs::write(rb.join("x/w"), "w środku").unwrap();
    for _ in 0..2 {
        a.sync().unwrap();
        b.sync().unwrap();
    }
    a.sync().unwrap();
    let t = tree(&ra);
    assert_eq!(t, tree(&rb));
    assert!(t.values().any(|c| c.as_deref() == Some(b"plik")));
    assert!(t.values().any(|c| c.as_deref() == Some("w środku".as_bytes())));
}

#[test]
fn rejects_wrong_key_and_replaced_server() {
    let e = Env::new();
    let (mut a, ra) = e.client("a");
    fs::write(ra.join("ważne"), "dane").unwrap();
    a.sync().unwrap();
    drop(a);
    let bad = Config { server: e.addr.clone(), remote: "test".into(), device: "z".into(), key: [7; 32].into() };
    assert!(format!("{:#}", init(&e.root("z"), &bad).unwrap_err()).contains("klucz"));
    // Milczący serwer to nie zły klucz.
    let mute = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let slow = Config { server: mute.local_addr().unwrap().to_string(), ..bad };
    let err = format!("{:#}", init(&e.root("y"), &slow).unwrap_err());
    assert!(err.contains("na czas") && !err.contains("klucz"), "{err}");

    // Folder podłączony do świeżego serwera ma odmówić pracy, a nie skasować pliki.
    let e2 = Env::new();
    let db = rusqlite::Connection::open(ra.join(".broccolino/state.db")).unwrap();
    db.execute("UPDATE kv SET v=? WHERE k='server'", [e2.addr.as_bytes()]).unwrap();
    db.execute("UPDATE kv SET v=? WHERE k='key'", [&e2.key[..]]).unwrap();
    drop(db);
    let mut a = Client::open(&ra).unwrap();
    assert!(a.sync().unwrap_err().to_string().contains("nie jest ten sam folder"));
    assert!(ra.join("ważne").exists());
}

#[cfg(windows)]
#[test]
fn locked_file_is_deferred_not_lost() {
    use std::os::windows::fs::OpenOptionsExt;
    let e = Env::new();
    let ((mut a, ra), (mut b, rb)) = (e.client("a"), e.client("b"));
    fs::write(ra.join("f"), "1").unwrap();
    a.sync().unwrap();
    b.sync().unwrap();
    fs::write(ra.join("f"), "nowe").unwrap();
    fs::write(ra.join("inny"), "2").unwrap();
    a.sync().unwrap();
    let lock = fs::OpenOptions::new().read(true).share_mode(1).open(rb.join("f")).unwrap();
    b.sync().unwrap();
    assert_eq!(b.pending(), ["f"]);
    assert!(rb.join("inny").exists(), "jeden zablokowany plik nie wstrzymuje reszty");
    drop(lock);
    b.sync().unwrap();
    assert!(b.pending().is_empty());
    assert_eq!(tree(&ra), tree(&rb));
}

#[test]
fn watch_propagates_quickly() {
    let e = Env::new();
    let ((mut a, ra), (mut b, rb)) = (e.client("a"), e.client("b"));
    std::thread::spawn(move || a.watch(|r, _| r.is_ok()));
    std::thread::spawn(move || b.watch(|r, _| r.is_ok()));
    std::thread::sleep(Duration::from_secs(1));
    let wait = |what: &str| {
        let t = Instant::now();
        while tree(&ra) != tree(&rb) {
            assert!(t.elapsed() < Duration::from_secs(15), "{what}: brak zbieżności");
            std::thread::sleep(Duration::from_millis(5));
        }
        eprintln!("{what}: {:?}", t.elapsed());
    };
    fs::create_dir_all(ra.join("p/q")).unwrap();
    fs::write(ra.join("p/q/f"), "x").unwrap();
    wait("nowy plik");
    fs::write(rb.join("p/q/f"), "edycja z drugiej strony").unwrap();
    wait("edycja");
    // Windows odmawia, dopóki klient ma otwarty plik z tego folderu, czyli przez ułamek sekundy po zapisie.
    let retry = |act: &dyn Fn() -> std::io::Result<()>| {
        let t = Instant::now();
        while let Err(e) = act() {
            assert!(e.kind() == std::io::ErrorKind::PermissionDenied && t.elapsed() < Duration::from_secs(5), "{e}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    retry(&|| fs::rename(ra.join("p"), ra.join("r")));
    wait("zmiana nazwy");
    retry(&|| fs::remove_dir_all(rb.join("r")));
    wait("usunięcie");
}

#[test]
fn versions_trash_and_restore() {
    let e = Env::new();
    let ((mut a, ra), (mut b, rb)) = (e.client("a"), e.client("b"));
    fs::create_dir_all(ra.join("dok/stare")).unwrap();
    let file = ra.join("dok/raport.txt");
    for text in ["pierwsza", "druga", "trzecia"] {
        fs::write(&file, text).unwrap();
        a.sync().unwrap();
    }
    fs::write(ra.join("dok/stare/x"), "iks").unwrap();
    a.sync().unwrap();

    // Zmiana nazwy nie trafia do kosza, a historia idzie za plikiem.
    fs::rename(ra.join("dok"), ra.join("praca")).unwrap();
    a.sync().unwrap();
    b.sync().unwrap();
    assert!(Remote::open(&ra).unwrap().trash().unwrap().0.is_empty());
    let file = ra.join("praca/raport.txt");
    let v = Remote::open(&file).unwrap().versions().unwrap().0;
    assert_eq!(v.iter().map(|v| v.size).collect::<Vec<_>>(), [7, 7, 5, 8]);
    assert!(v[0].until.is_none() && v[1].path == "dok/raport.txt");

    // Numer wersji innego pliku lub folderu to błąd, nie podmiana treści.
    let other = Remote::open(&ra.join("praca/stare/x")).unwrap().versions().unwrap().0[0].rev;
    for wrong in [other, 1, 9999] {
        assert!(Remote::open(&file).unwrap().restore(Some(wrong)).is_err(), "{wrong}");
    }

    // Wcześniejsza wersja wraca na wszystkie urządzenia, a zastąpiona zostaje w historii.
    assert_eq!(Remote::open(&file).unwrap().restore(Some(v[3].rev)).unwrap(), 1);
    a.sync().unwrap();
    b.sync().unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "pierwsza");
    assert_eq!(tree(&ra), tree(&rb));
    assert_eq!(Remote::open(&file).unwrap().versions().unwrap().0.len(), 5);

    // Cały usunięty folder, przywracany z drugiego urządzenia.
    let before = tree(&ra);
    fs::remove_dir_all(ra.join("praca")).unwrap();
    a.sync().unwrap();
    b.sync().unwrap();
    assert!(tree(&rb).is_empty());
    assert_eq!(Remote::open(&rb).unwrap().trash().unwrap().0.len(), 2);
    assert_eq!(Remote::open(&rb.join("praca")).unwrap().restore(None).unwrap(), 2);
    a.sync().unwrap();
    b.sync().unwrap();
    assert_eq!(tree(&ra), before);
    assert_eq!(tree(&rb), before);
    assert!(Remote::open(&ra).unwrap().trash().unwrap().0.is_empty());

    // Pojedynczy plik z usuniętego folderu; reszta zostaje w koszu aż do opróżnienia.
    fs::remove_dir_all(ra.join("praca")).unwrap();
    a.sync().unwrap();
    assert_eq!(Remote::open(&ra.join("praca/stare/x")).unwrap().restore(None).unwrap(), 1);
    a.sync().unwrap();
    assert_eq!(fs::read_to_string(ra.join("praca/stare/x")).unwrap(), "iks");
    assert_eq!(Remote::open(&ra).unwrap().empty_trash().unwrap(), 1);
    assert_eq!(Remote::open(&file).unwrap().restore(None).unwrap(), 0);
    assert!(Remote::open(&ra.join("praca/stare/x")).unwrap().versions().unwrap().0.len() > 1, "żywy plik zachowuje historię");
}

#[test]
fn space_is_reclaimed_and_forgotten_blocks_are_resent() {
    let e = Env::forgetful();
    let ((mut a, ra), (mut b, rb)) = (e.client("a"), e.client("b"));
    let used = || -> u64 { fs::read_dir(e.root("server/packs")).unwrap().flatten().map(|f| f.metadata().map_or(0, |m| m.len())).sum() };
    fs::write(ra.join("zostaje"), Rng(8).bytes(3 << 20)).unwrap();
    fs::write(ra.join("znika"), Rng(9).bytes(20 << 20)).unwrap();
    a.sync().unwrap();
    b.sync().unwrap();
    assert!(used() > 23 << 20);
    fs::remove_file(ra.join("znika")).unwrap();
    a.sync().unwrap();
    let t = Instant::now();
    while used() > 5 << 20 {
        assert!(t.elapsed() < Duration::from_secs(20), "miejsce nie wróciło: {}", used());
        std::thread::sleep(Duration::from_millis(50));
    }
    // B było w tym czasie odłączone i tylko przeniosło plik, którego serwer już nie ma.
    fs::rename(rb.join("znika"), rb.join("przeniesione")).unwrap();
    b.sync().unwrap();
    a.sync().unwrap();
    assert!(tree(&ra) == tree(&rb));
    assert_eq!(tree(&ra).len(), 2);
}

/// Nazwy różniące się tylko wielkością liter: na Linuksie możliwe, na Windowsie nie.
#[test]
#[cfg(target_os = "linux")]
fn case_twins_are_separated() {
    let e = Env::new();
    let ((mut a, ra), (mut b, rb)) = (e.client("a"), e.client("b"));
    fs::create_dir_all(ra.join("Dok")).unwrap();
    fs::write(ra.join("Dok/x"), "duże").unwrap();
    a.sync().unwrap();
    fs::create_dir_all(rb.join("dok")).unwrap();
    fs::write(rb.join("dok/x"), "małe").unwrap();
    b.sync().unwrap();
    a.sync().unwrap();
    assert!(b.pending().is_empty());
    let t = tree(&ra);
    assert_eq!(t, tree(&rb));
    assert_eq!(t["Dok/x"].as_deref(), Some("duże".as_bytes()));
    assert!(t.iter().any(|(p, c)| p.starts_with("dok (konflikt b") && c.as_deref() == Some("małe".as_bytes())));
    // Sama zmiana wielkości liter to zwykła zmiana nazwy.
    fs::rename(ra.join("Dok"), ra.join("DOK")).unwrap();
    a.sync().unwrap();
    b.sync().unwrap();
    assert!(rb.join("DOK/x").exists() && !rb.join("Dok").exists());
}

/// Pliki o tym samym rozmiarze i czasie zapisu, np. z jednego archiwum, zamienione miejscami.
#[test]
fn same_size_and_time_is_not_same_file() {
    let e = Env::new();
    let ((mut a, ra), (mut b, rb)) = (e.client("a"), e.client("b"));
    let time = std::time::SystemTime::now() - Duration::from_secs(1000);
    let put = |p: &Path, s: &str| {
        fs::write(p, s).unwrap();
        fs::File::options().write(true).open(p).unwrap().set_modified(time).unwrap();
    };
    for (n, s) in [("1", "jeden"), ("2", "dwaaa"), ("3", "trzyy"), ("4", "czter")] {
        put(&ra.join(n), s);
    }
    a.sync().unwrap();
    b.sync().unwrap();
    // 2 zajmuje miejsce 1.
    fs::remove_file(ra.join("1")).unwrap();
    fs::rename(ra.join("2"), ra.join("1")).unwrap();
    a.sync().unwrap();
    b.sync().unwrap();
    assert_eq!(fs::read_to_string(rb.join("1")).unwrap(), "dwaaa");
    // To samo z 4 i 3, ale 3 zmieniło się tymczasem na serwerze: obie treści muszą przetrwać.
    fs::write(rb.join("3"), "nowa treść").unwrap();
    b.sync().unwrap();
    fs::remove_file(ra.join("3")).unwrap();
    fs::rename(ra.join("4"), ra.join("3")).unwrap();
    a.sync().unwrap();
    b.sync().unwrap();
    let t = tree(&rb);
    assert_eq!(t, tree(&ra));
    let all: Vec<_> = t.into_values().flatten().collect();
    assert!(all.contains(&b"czter".to_vec()) && all.contains(&"nowa treść".as_bytes().to_vec()));
}

/// Zegar plików tyka co kilka ms: zapis tuż po odczycie może mieć ten sam czas.
#[test]
fn rewrite_within_clock_tick_is_noticed() {
    let e = Env::new();
    let ((mut a, ra), (mut b, rb)) = (e.client("a"), e.client("b"));
    for i in 0..150 {
        fs::write(ra.join("x"), format!("a{i:04}")).unwrap();
        a.sync().unwrap();
        fs::write(ra.join("x"), format!("b{i:04}")).unwrap();
        a.sync().unwrap();
        b.sync().unwrap();
        assert_eq!(fs::read_to_string(rb.join("x")).unwrap(), format!("b{i:04}"));
    }
}

#[test]
fn server_disk_error_is_reported() {
    let e = Env::forgetful();
    let ((mut a, ra), (mut b, rb)) = (e.client("a"), e.client("b"));
    // Katalog w miejscu następnych paczek: serwer nie może otworzyć nowego pliku.
    let packs = e.root("server/packs");
    let blocked: Vec<_> = (0..50).map(|i| packs.join(format!("{i:08}.pack"))).filter(|p| fs::create_dir(p).is_ok()).collect();
    fs::write(ra.join("x"), Rng(5).bytes(30 << 20)).unwrap();
    let err = format!("{:#}", a.sync().unwrap_err());
    assert!(err.contains("błąd dysku serwera"), "{err}");
    blocked.iter().for_each(|p| fs::remove_dir(p).unwrap());
    a.sync().unwrap();
    b.sync().unwrap();
    assert!(tree(&ra) == tree(&rb));
}

/// Serwer, który zapomina po chwili, może skasować treść między listą zmian a jej pobraniem.
/// Wtedy pojedyncza synchronizacja ma prawo się nie udać, ale następna musi.
fn sync_with(c: &mut Client, forgetful: bool) -> Result<Stats, String> {
    let mut tries = if forgetful { 5 } else { 1 };
    loop {
        tries -= 1;
        match c.sync() {
            Err(e) if tries > 0 && format!("{e:#}").contains("brak bloku na serwerze") => {}
            r => return r.map_err(|e| format!("{e:#}")),
        }
    }
}

/// Trzy urządzenia losowo zmieniają te same ścieżki. Na końcu muszą mieć
/// identyczne drzewa, a żadna treść nie może zniknąć bez jawnej zmiany.
fn chaos(seed: u64) {
    let forgetful = seed.is_multiple_of(2);
    let e = if forgetful { Env::forgetful() } else { Env::new() };
    // W co trzecim przebiegu dwa urządzenia widzą tylko folder „M”, a pierwsze całe drzewo
    // i stale zmienia też coś obok, więc rewizje folderu i serwera się rozjeżdżają.
    let part = if seed % 3 == 1 { "M" } else { "" };
    let mut c: Vec<_> = [("a", ""), ("b", part), ("c", part)].iter().map(|(n, at)| e.client_at(n, at)).collect();
    if !part.is_empty() {
        sync_with(&mut c[0].0, forgetful).unwrap();
        c[0].1.push(part);
        assert!(c[0].1.is_dir());
    }
    let mut r = Rng(seed * 7919 + 1);
    let names = ["x", "y", "d", "D", "e.txt"];
    // Wartości, które ktoś zapisał i których nikt świadomie nie nadpisał ani nie usunął.
    let mut alive: Vec<Vec<u8>> = Vec::new();
    let under = |p: &Path| -> Vec<Vec<u8>> {
        if p.is_dir() { tree(p).into_values().flatten().collect() } else { fs::read(p).into_iter().collect() }
    };
    let mut serial = 0;
    for step in 0..60 {
        if !part.is_empty() && r.next(3) == 0 {
            fs::write(e.root("a").join(format!("obok{}", r.next(3))), format!("{step}")).unwrap();
        }
        let i = r.next(3);
        let root = c[i].1.clone();
        let mut p = root.clone();
        for _ in 0..=r.next(3) {
            p.push(names[r.next(names.len())]);
        }
        match r.next(10) {
            0..=4 => {
                if p.is_dir() || fs::create_dir_all(p.parent().unwrap()).is_err() {
                    continue;
                }
                let old = fs::read(&p).ok();
                serial += 1;
                let mut data = format!("{seed}-{serial}").into_bytes();
                if r.next(8) == 0 {
                    data.extend(r.bytes(700_000));
                }
                alive.retain(|x| Some(x) != old.as_ref());
                alive.push(data.clone());
                fs::write(&p, data).unwrap();
            }
            5 => drop(fs::create_dir_all(&p)),
            6 | 7 => {
                let gone = under(&p);
                alive.retain(|x| !gone.contains(x));
                let _ = if p.is_dir() { fs::remove_dir_all(&p) } else { fs::remove_file(&p) };
            }
            _ => {
                let to = root.join(names[r.next(names.len())]);
                if !to.exists() && !to.starts_with(&p) {
                    let _ = fs::rename(&p, &to);
                }
            }
        }
        if step % 15 == 14 {
            // Wszystkie naraz: commity ścigają się na serwerze.
            std::thread::scope(|s| {
                for (x, _) in &mut c {
                    s.spawn(move || sync_with(x, forgetful).unwrap_or_else(|e| panic!("seed {seed}, krok {step}: {e}")));
                }
            });
        } else if r.next(4) == 0 {
            let k = r.next(3);
            sync_with(&mut c[k].0, forgetful).unwrap_or_else(|e| panic!("seed {seed}, krok {step}: {e}"));
        }
    }
    for _ in 0..4 {
        for (x, _) in &mut c {
            sync_with(x, forgetful).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
        }
    }
    let t = tree(&c[0].1);
    for (x, root) in &mut c {
        assert_eq!(x.pending(), Vec::<&str>::new(), "seed {seed}");
        assert!(tree(root) == t, "seed {seed}: drzewa się różnią\n{:?}\n{:?}", t.keys(), tree(root).keys());
        assert_eq!(x.sync().unwrap(), Default::default(), "seed {seed}: brak stabilizacji");
    }
    let all: Vec<_> = t.into_values().flatten().collect();
    for x in &alive {
        assert!(all.contains(x), "seed {seed}: zginęła treść {:?}", String::from_utf8_lossy(&x[..x.len().min(20)]));
    }
}

/// Urządzenia łączą się z różnymi miejscami jednego drzewa.
#[test]
fn folders_of_one_tree() {
    let e = Env::new();
    let ((mut all, ra), (mut inv, ri)) = (e.client("a"), e.client_at("b", "Dom/Faktury"));
    all.sync().unwrap();
    assert!(ra.join("Dom/Faktury").is_dir(), "połączenie zakłada brakujący folder");
    let big = Rng(5).bytes(3 << 20);
    fs::write(ri.join("duży"), &big).unwrap();
    fs::write(ra.join("luzem.txt"), "poza folderem").unwrap();
    inv.sync().unwrap();
    all.sync().unwrap();
    assert_eq!(fs::read(ra.join("Dom/Faktury/duży")).unwrap(), big);
    assert_eq!(inv.sync().unwrap(), Stats::default());
    assert_eq!(tree(&ri).len(), 1, "reszta drzewa tu nie trafia");

    // Przeniesienie między folderami głównymi nie przesyła treści i zachowuje historię.
    fs::create_dir(ra.join("Praca")).unwrap();
    fs::rename(ra.join("Dom/Faktury/duży"), ra.join("Praca/duży")).unwrap();
    let up = all.sync().unwrap();
    assert_eq!((up.bytes_up, up.bytes_read), (0, 0));
    inv.sync().unwrap();
    assert!(tree(&ri).is_empty());
    assert_eq!(Remote::open(&ra.join("Praca/duży")).unwrap().versions().unwrap().0.len(), 2);
    let (mut work, rw) = e.client_at("c", "/Praca/");
    work.sync().unwrap();
    let v = Remote::open(&rw.join("duży")).unwrap().versions().unwrap().0;
    assert_eq!(v.iter().map(|v| v.path.as_str()).collect::<Vec<_>>(), ["duży", "/Dom/Faktury/duży"]);

    // Kosz widać i opróżnia się tylko w połączonym folderze.
    fs::remove_file(rw.join("duży")).unwrap();
    work.sync().unwrap();
    all.sync().unwrap();
    fs::remove_file(ra.join("luzem.txt")).unwrap();
    all.sync().unwrap();
    let paths = |r: &Path| Remote::open(r).unwrap().trash().unwrap().0.into_iter().map(|v| v.path).collect::<Vec<_>>();
    assert_eq!((paths(&rw), paths(&ri)), (vec!["duży".into()], vec![]));
    assert_eq!(paths(&ra), ["Praca/duży", "luzem.txt"]);
    assert_eq!(Remote::open(&rw.join("duży")).unwrap().restore(None).unwrap(), 1);
    work.sync().unwrap();
    assert_eq!(fs::read(rw.join("duży")).unwrap(), big);
    assert_eq!(Remote::open(&ri).unwrap().empty_trash().unwrap(), 0);
    assert_eq!(paths(&ra), ["luzem.txt"]);

    // Usunięcie albo zmiana nazwy połączonego folderu nie kasuje plików na jego urządzeniu.
    all.sync().unwrap();
    fs::rename(ra.join("Praca"), ra.join("Biuro")).unwrap();
    all.sync().unwrap();
    for _ in 0..2 {
        let err = format!("{:#}", work.sync().unwrap_err());
        assert!(err.contains("nie ma już folderu „Praca”"), "{err}");
    }
    fs::create_dir(ra.join("Praca")).unwrap();
    all.sync().unwrap();
    assert!(format!("{:#}", work.sync().unwrap_err()).contains("nie jest ten sam folder"));
    assert_eq!(fs::read(rw.join("duży")).unwrap(), big);

    // Połączenie z folderem o innej wielkości liter albo z plikiem jest odrzucane od razu.
    let cfg = |p: &str| Config { server: e.addr.clone(), remote: p.into(), device: "z".into(), key: e.key.into() };
    for p in ["dom", "Biuro/duży", "../x", "a//b"] {
        assert!(init(&e.root("z"), &cfg(p)).is_err(), "{p}");
    }
}

#[test]
fn watch_works_between_folders() {
    let e = Env::new();
    let ((mut b, rb), (mut a, ra)) = (e.client_at("b", "Dom"), e.client("a"));
    std::thread::spawn(move || a.watch(|r, _| r.is_ok()));
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || b.watch(|r, _| r.map_err(|e| tx.send(format!("{e:#}"))).is_ok()));
    std::thread::sleep(Duration::from_secs(1));
    for (i, (from, to)) in [(ra.join("Dom"), rb.clone()), (rb.clone(), ra.join("Dom"))].into_iter().enumerate() {
        fs::write(ra.join(format!("szum{i}")), "x").unwrap();
        fs::write(from.join(format!("f{i}")), "treść").unwrap();
        let t = Instant::now();
        while fs::read(to.join(format!("f{i}"))).ok().as_deref() != Some("treść".as_bytes()) {
            assert!(t.elapsed() < Duration::from_secs(5), "zmiana {i} nie dotarła");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    // Zniknięcie folderu z serwera urządzenie zgłasza od razu, a pliki zostają.
    fs::rename(ra.join("Dom"), ra.join("Inny")).unwrap();
    let err = rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(err.contains("nie ma już folderu"), "{err}");
    assert!(rb.join("f0").exists() && rb.join("f1").exists());
}

#[test]
fn chaos_a() {
    (1..=25).for_each(chaos);
}
#[test]
fn chaos_b() {
    (101..=125).for_each(chaos);
}

/// Szerszy przebieg na żądanie: BROC_SEED=1000 cargo test chaos_many -- --ignored
#[test]
#[ignore]
fn chaos_many() {
    let from: u64 = std::env::var("BROC_SEED").map_or(1000, |s| s.parse().unwrap());
    (from..from + 100).for_each(chaos);
}
