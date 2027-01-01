//! The virtual drive. A separate process reads and changes the files, because only for other programs
//! does the system download the content by itself, as it does for Explorer and Word.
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
                eprintln!("not disconnected: {}: {e:#}", r.display());
            }
        }
    }
}

/// Runs a command in a separate process.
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
#[ignore = "run by the other tests"]
fn other_process() {
    let Some(p) = std::env::var_os("PLIK").map(PathBuf::from) else { return };
    let out = std::env::var_os("WYNIK").unwrap();
    match std::env::var("CO").unwrap().split_once(':').unwrap() {
        ("read", _) => fs::write(out, fs::read(p).unwrap()).unwrap(),
        ("end", n) => {
            let mut f = fs::File::open(p).unwrap();
            std::io::Seek::seek(&mut f, std::io::SeekFrom::End(-n.parse::<i64>().unwrap())).unwrap();
            let mut b = Vec::new();
            std::io::Read::read_to_end(&mut f, &mut b).unwrap();
            fs::write(out, b).unwrap();
        }
        ("append", t) => {
            let mut f = fs::File::options().append(true).open(p).unwrap();
            // Windows refuses the first append to a file whose content it is only just downloading.
            if let Err(e) = std::io::Write::write_all(&mut f, t.as_bytes()) {
                assert_eq!(e.raw_os_error(), Some(1450));
                std::io::Write::write_all(&mut f, t.as_bytes()).unwrap();
            }
        }
        ("write", t) => fs::write(p, t).unwrap(),
        ("tree", _) => fs::write(out, serde_json::to_vec(&tree(&p)).unwrap()).unwrap(),
        x => panic!("{x:?}"),
    }
}

/// Path -> hash of the content (None for a directory).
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
    serde_json::from_slice(&other("tree:", root).unwrap()).unwrap()
}
fn online(p: &Path) -> bool {
    fs::symlink_metadata(p).unwrap().file_attributes() & ONLINE_ONLY != 0
}
/// After a read, Windows takes the mark off the file with a delay of some tens of milliseconds.
fn on_disk(p: &Path) -> bool {
    let start = Instant::now();
    while online(p) && start.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(5));
    }
    !online(p)
}
/// Reads until the content stays on the disk. When a program closes a file the moment it has the data, a busy Windows
/// sometimes gives up storing it, and the file is downloaded again the next time.
fn read_and_keep(p: &Path) -> Vec<u8> {
    for _ in 0..20 {
        let b = other("read:", p).unwrap();
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(500) {
            if !online(p) {
                return b;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    panic!("{} does not stay on the disk", p.display());
}
fn attrib(arg: &str, p: &Path) {
    assert!(Command::new("attrib").arg(arg).arg(p).status().unwrap().success());
}
fn bytes(seed: u64, n: usize) -> Vec<u8> {
    let mut v = vec![0; n];
    blake3::Hasher::new().update(&seed.to_le_bytes()).finalize_xof().fill(&mut v);
    v
}
/// Synchronizes until the files chosen to stay are downloaded.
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
    fs::create_dir_all(ra.join("Photos/2026")).unwrap();
    fs::create_dir(ra.join("empty")).unwrap();
    fs::write(ra.join("Photos/2026/film.bin"), &big).unwrap();
    fs::write(ra.join("note.txt"), "żółć").unwrap();
    fs::write(ra.join("nothing"), "").unwrap();
    a.sync().unwrap();
    let s = b.sync().unwrap();
    assert_eq!((s.downloaded_files, s.bytes_down), (3, 0), "{s:?}");
    let film = rb.join("Photos/2026/film.bin");
    for p in ["Photos/2026/film.bin", "note.txt"] {
        let (x, y) = (fs::metadata(ra.join(p)).unwrap(), fs::metadata(rb.join(p)).unwrap());
        assert_eq!((x.len(), x.modified().unwrap()), (y.len(), y.modified().unwrap()));
        assert!(online(&rb.join(p)));
    }
    // A program reads the end of a big file, and then all of it.
    let start = Instant::now();
    assert_eq!(other("end:100", &film).unwrap(), &big[big.len() - 100..]);
    println!("end 200 MB: {:?}", start.elapsed());
    let start = Instant::now();
    assert!(other("read:", &film).unwrap() == big);
    println!("all 200 MB: {:?}", start.elapsed());
    assert_eq!(tree(&ra), seen(&rb));
    assert!(on_disk(&film));
    // Downloading the content alone is not a change.
    assert_eq!(b.sync().unwrap(), Stats::default());
    assert_eq!(a.sync().unwrap(), Stats::default());
}

/// Files of different sizes in one folder: their descriptions have different lengths.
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

/// One program closes a big file while it is being downloaded, and another is just opening it.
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
        let first = std::thread::spawn(move || other("end:100", &q).unwrap());
        std::thread::sleep(Duration::from_millis(i * 15));
        assert!(other("read:", &p).unwrap() == bytes(i, 50_000_000));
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
    // Appending to a file that is not on the disk; overwriting; a new file; a move; a deletion.
    other("append:end", &rb.join("d0/0.bin")).unwrap();
    other("write:short", &rb.join("d0/3.bin")).unwrap();
    other("write:new", &rb.join("d1/new.txt")).unwrap();
    fs::rename(rb.join("d2"), rb.join("d1/moved")).unwrap();
    fs::rename(rb.join("d0/6.bin"), rb.join("d0/sixth.bin")).unwrap();
    fs::remove_file(rb.join("d0/9.bin")).unwrap();
    let s = b.sync().unwrap();
    assert!(s.bytes_up < 101_000 && s.conflicts == 0 && b.pending().is_empty(), "{s:?} {:?}", b.pending());
    assert!(online(&rb.join("d1/moved/2.bin")) && online(&rb.join("d0/sixth.bin")));
    a.sync().unwrap();
    let t = tree(&ra);
    assert_eq!(t["d0/0.bin"], Some(*blake3::hash(&[bytes(0, 100_000), b"end".to_vec()].concat()).as_bytes()));
    assert_eq!(t, seen(&rb));

    // A downloaded file gets its new content at once, and one that was not downloaded only a new description.
    fs::write(ra.join("d0/0.bin"), "new version").unwrap();
    fs::write(ra.join("d1/1.bin"), "new as well").unwrap();
    a.sync().unwrap();
    let (mut c, rc) = e.client("c", true);
    c.sync().unwrap();
    other("read:", &rc.join("d0/0.bin")).unwrap();
    fs::write(ra.join("d0/0.bin"), "still newer").unwrap();
    fs::write(ra.join("d1/1.bin"), "newer too").unwrap();
    a.sync().unwrap();
    c.sync().unwrap();
    assert!(!online(&rc.join("d0/0.bin")) && online(&rc.join("d1/1.bin")));
    b.sync().unwrap();
    assert_eq!((tree(&ra), tree(&ra)), (seen(&rb), seen(&rc)));

    // Editing the same file on both sides leaves both versions.
    fs::write(ra.join("d0/0.bin"), "version a").unwrap();
    other("write:version c", &rc.join("d0/0.bin")).unwrap();
    a.sync().unwrap();
    assert_eq!(c.sync().unwrap().conflicts, 1);
    a.sync().unwrap();
    assert_eq!(tree(&ra), seen(&rc));
    assert_eq!(tree(&ra).keys().filter(|k| k.contains("conflict")).count(), 1);
}

#[test]
fn explorer_menu_decides_what_stays() {
    let mut e = Env::new();
    let ((mut a, ra), (mut b, rb)) = (e.client("a", false), e.client("b", true));
    fs::create_dir(ra.join("Contracts")).unwrap();
    for i in 0..30 {
        fs::write(ra.join(format!("Contracts/{i}.txt")), bytes(i, 50_000)).unwrap();
    }
    fs::write(ra.join("other.txt"), "x").unwrap();
    a.sync().unwrap();
    b.sync().unwrap();
    // “Always keep on this device” on a folder: Explorer marks everything inside too.
    attrib("+p", &rb.join("Contracts"));
    (0..30).for_each(|i| attrib("+p", &rb.join(format!("Contracts/{i}.txt"))));
    settle(&mut b);
    (0..30).for_each(|i| assert!(!online(&rb.join(format!("Contracts/{i}.txt")))));
    assert!(online(&rb.join("other.txt")));
    // A new and a changed file in such a folder is local at once as well.
    fs::write(ra.join("Contracts/new.txt"), "new").unwrap();
    fs::write(ra.join("Contracts/1.txt"), "changed").unwrap();
    a.sync().unwrap();
    settle(&mut b);
    assert_eq!(fs::read(rb.join("Contracts/new.txt")).unwrap(), b"new");
    assert_eq!(fs::read(rb.join("Contracts/1.txt")).unwrap(), b"changed");
    // “Free up space”: the content leaves the disk, but the file stays and can still be opened.
    let p = rb.join("Contracts/1.txt");
    attrib("-p", &p);
    attrib("+u", &p);
    settle(&mut b);
    assert!(online(&p));
    assert_eq!(other("read:", &p).unwrap(), b"changed");
    settle(&mut b);
    assert!(on_disk(&p), "an open file has to stay on the disk");
    // A change that has not been sent must not be given up.
    other("write:not sent", &p).unwrap();
    attrib("+u", &p);
    settle(&mut b);
    settle(&mut b);
    a.sync().unwrap();
    assert_eq!(fs::read_to_string(ra.join("Contracts/1.txt")).unwrap(), "not sent");
    assert_eq!(tree(&ra), seen(&rb));
}

/// Two virtual drives and an ordinary folder change the same tree at random.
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
            2 if p.is_file() => drop(other(&format!("append:{step}"), &p).unwrap()),
            3 => drop(fs::rename(&p, &q)),
            4 => drop(fs::remove_file(&p)),
            5 if p.is_file() => drop(other("read:", &p).unwrap()),
            6 if p.is_file() => attrib(["+p", "-p"][next(2)], &p),
            7 if p.is_file() => ["-p", "+u"].iter().for_each(|a| attrib(a, &p)),
            _ => drop(c.sync().unwrap()),
        }
    }
    // More rounds, until no side changes anything any more.
    for round in 0.. {
        assert!(round < 20, "seed {seed}: it does not converge");
        let quiet = v.iter_mut().map(|(c, _)| settle(c) == Stats::default() && c.pending().is_empty()).fold(true, |a, b| a & b);
        if quiet {
            break;
        }
    }
    let t: Vec<Tree> = v.iter().map(|(_, r)| seen(r)).collect();
    assert!(t[0] == t[2] && t[1] == t[2], "seed {seed}: {:#?}", t.iter().map(|t| t.keys().collect::<Vec<_>>()).collect::<Vec<_>>());
    drop(v);
}

#[test]
fn chaos_few() {
    (1..=4).for_each(chaos);
}

#[test]
#[ignore = "long: cargo test --release --test cloud chaos_many -- --ignored"]
fn chaos_many() {
    // Ordinary threads: the engine uses the rayon pool itself and must not wait in it for other scenarios.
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

/// “Keep everything on this computer”: also what appears later in the main folder.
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
    // An exception chosen in the Explorer menu stays one, and new things are downloaded by themselves.
    attrib("+u", &rb.join("y"));
    attrib("+u", &rb.join("d"));
    attrib("+u", &rb.join("d/z"));
    settle(&mut b);
    fs::create_dir(ra.join("new")).unwrap();
    fs::write(ra.join("new/n"), bytes(2, 60_000)).unwrap();
    fs::write(ra.join("d/n"), bytes(3, 60_000)).unwrap();
    a.sync().unwrap();
    settle(&mut b);
    settle(&mut b);
    assert!(online(&rb.join("y")) && online(&rb.join("d/z")) && online(&rb.join("d/n")));
    assert!(!online(&rb.join("new/n")) && !online(&rb.join("x")));
    // Turning it off removes nothing from the disk; later news stays only on the server.
    set_keep_all(&rb, false).unwrap();
    fs::write(ra.join("late"), bytes(4, 60_000)).unwrap();
    a.sync().unwrap();
    settle(&mut b);
    assert!(!online(&rb.join("x")) && online(&rb.join("late")));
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
    assert_eq!(read_and_keep(&rb.join("d/a.txt")), b"aaa");
    drop(b);
    // The program is not running: a downloaded file opens, and another reports an error instead of hanging.
    assert_eq!(other("read:", &rb.join("d/a.txt")).unwrap(), b"aaa");
    let start = Instant::now();
    assert!(other("read:", &rb.join("d/b.txt")).is_err());
    assert!(start.elapsed() < Duration::from_secs(10), "{:?}", start.elapsed());
    fs::rename(rb.join("d/b.txt"), rb.join("b2.txt")).unwrap();
    let mut b = Client::open(&rb).unwrap();
    assert_eq!(b.sync().unwrap().bytes_up, 0);
    assert_eq!(read_and_keep(&rb.join("b2.txt")), b"bbb");
    fs::write(ra.join("c.txt"), "ccc").unwrap();
    a.sync().unwrap();
    b.sync().unwrap();
    drop(b);
    // Disconnecting leaves what is on the disk and deletes nothing on the server.
    leave_virtual(&rb).unwrap();
    e.roots.clear();
    assert_eq!(tree(&rb).keys().collect::<Vec<_>>(), ["b2.txt", "d", "d/a.txt"]);
    a.sync().unwrap();
    assert_eq!(tree(&ra).len(), 4);
}

/// Disconnecting that was broken off halfway, e.g. by a power cut, must not delete files on the server.
#[test]
fn interrupted_leaving_is_harmless() {
    let mut e = Env::new();
    let ((mut a, ra), (mut b, rb)) = (e.client("a", false), e.client("b", true));
    (0..10).for_each(|i| fs::write(ra.join(format!("{i}.txt")), "content").unwrap());
    a.sync().unwrap();
    b.sync().unwrap();
    other("read:", &rb.join("9.txt")).unwrap();
    drop(b);
    let db = rusqlite::Connection::open(rb.join(".broccolino/state.db")).unwrap();
    db.execute("INSERT INTO kv(k, v) VALUES('leaving', x'31')", []).unwrap();
    drop(db);
    (0..5).for_each(|i| fs::remove_file(rb.join(format!("{i}.txt"))).unwrap());
    assert!(Client::open(&rb).is_err());
    // Connecting again finishes the disconnecting by itself and starts anew.
    let (mut b, _) = e.client("b", true);
    b.sync().unwrap();
    a.sync().unwrap();
    assert_eq!(tree(&ra).len(), 10);
    assert_eq!(tree(&ra), seen(&rb));
}

/// A file held by another program delays disconnecting or breaks it off, but not for good.
#[test]
fn leaving_survives_a_busy_file() {
    use std::os::windows::fs::OpenOptionsExt;
    let mut e = Env::new();
    let ((mut a, ra), (mut b, rb)) = (e.client("a", false), e.client("b", true));
    fs::write(ra.join("x"), "x").unwrap();
    a.sync().unwrap();
    b.sync().unwrap();
    drop(b);
    fs::write(rb.join(".broccolino/busy"), "").unwrap();
    let hold = || fs::OpenOptions::new().read(true).share_mode(0).open(rb.join(".broccolino/busy")).unwrap();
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

/// The entry on the left side of Explorer disappears when the drive is disconnected.
#[test]
fn explorer_entry_comes_and_goes() {
    let e = Env::new();
    let root = e.dir.path().join("Broccolino-test");
    fs::create_dir(&root).unwrap();
    // On the GitHub runner the temporary folder has a short name, and the registry has the full one.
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
    let copies = Command::new("reg").args(["query", r"HKCU\Software\Classes\WOW6432Node\CLSID", "/s", "/f"]).arg(&root).output().unwrap();
    assert!(!String::from_utf8_lossy(&copies.stdout).contains("Broccolino-test"), "an entry for 32-bit programs has stayed");
}
