use std::fs::{File, Metadata};
use std::io;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[cfg(windows)]
fn read_at(f: &File, b: &mut [u8], off: u64) -> io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(f, b, off)
}
#[cfg(windows)]
fn write_at(f: &File, b: &[u8], off: u64) -> io::Result<usize> {
    std::os::windows::fs::FileExt::seek_write(f, b, off)
}
#[cfg(unix)]
fn read_at(f: &File, b: &mut [u8], off: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(f, b, off)
}
#[cfg(unix)]
fn write_at(f: &File, b: &[u8], off: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::write_at(f, b, off)
}

pub fn pread(f: &File, mut b: &mut [u8], mut off: u64) -> io::Result<()> {
    while !b.is_empty() {
        match read_at(f, b, off) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                b = &mut b[n..];
                off += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

pub fn pwrite(f: &File, mut b: &[u8], mut off: u64) -> io::Result<()> {
    while !b.is_empty() {
        match write_at(f, b, off) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => {
                b = &b[n..];
                off += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

pub fn mtime_ns(m: &Metadata) -> i64 {
    match m.modified().map(|t| t.duration_since(UNIX_EPOCH)) {
        Ok(Ok(d)) => d.as_nanos() as i64,
        Ok(Err(e)) => -(e.duration().as_nanos() as i64),
        Err(_) => 0,
    }
}

pub fn from_ns(ns: i64) -> SystemTime {
    let d = Duration::from_nanos(ns.unsigned_abs());
    if ns >= 0 { UNIX_EPOCH + d } else { UNIX_EPOCH - d }
}

pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0; N];
    getrandom::getrandom(&mut b).expect("no system source of randomness");
    b
}

/// Creates a file that only its owner can read on Unix.
pub fn write_private(p: &std::path::Path, b: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(p)?;
    f.write_all(b)?;
    f.sync_all()
}

/// A connection that sees the database as it is now, whatever anybody writes later.
pub fn pin_db(p: &std::path::Path) -> anyhow::Result<rusqlite::Connection> {
    let c = rusqlite::Connection::open(p)?;
    c.busy_timeout(Duration::from_secs(30))?;
    c.execute_batch("BEGIN")?;
    c.query_row("SELECT COUNT(*) FROM sqlite_master", [], |_| Ok(()))?;
    Ok(c)
}

/// Copies such a picture to another file.
pub fn copy_db(from: rusqlite::Connection, to: &std::path::Path) -> anyhow::Result<()> {
    let mut to = rusqlite::Connection::open(to)?;
    rusqlite::backup::Backup::new(&from, &mut to)?.run_to_completion(1 << 14, Duration::ZERO, None)?;
    to.pragma_update(None, "journal_mode", "DELETE")?; // one file, without a journal beside it
    Ok(())
}

/// Lowercase without accents, always character for character: "Łukasz" is found by "luk", and "Café" by "cafe".
pub fn fold(s: &str) -> String {
    s.chars().map(|c| match c.to_lowercase().next().unwrap_or(c) {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' | 'ǎ' | 'ǟ' | 'ǡ' | 'ǻ' | 'ȁ' | 'ȃ' | 'ȧ' => 'a',
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
        'ď' | 'đ' | 'ð' => 'd',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' | 'ȅ' | 'ȇ' | 'ȩ' => 'e',
        'ĝ' | 'ğ' | 'ġ' | 'ģ' | 'ǧ' | 'ǵ' => 'g',
        'ĥ' | 'ȟ' | 'ħ' => 'h',
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ǐ' | 'ȉ' | 'ȋ' | 'ı' => 'i',
        'ĵ' | 'ǰ' => 'j',
        'ķ' | 'ǩ' => 'k',
        'ĺ' | 'ļ' | 'ľ' | 'ł' => 'l',
        'ñ' | 'ń' | 'ņ' | 'ň' | 'ǹ' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ō' | 'ŏ' | 'ő' | 'ơ' | 'ǒ' | 'ǫ' | 'ǭ' | 'ȍ' | 'ȏ' | 'ȫ' | 'ȭ' | 'ȯ' | 'ȱ' | 'ø' => 'o',
        'ŕ' | 'ŗ' | 'ř' | 'ȑ' | 'ȓ' => 'r',
        'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => 's',
        'ţ' | 'ť' | 'ț' | 'ŧ' => 't',
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' | 'ư' | 'ǔ' | 'ǖ' | 'ǘ' | 'ǚ' | 'ǜ' | 'ȕ' | 'ȗ' => 'u',
        'ŵ' => 'w',
        'ý' | 'ÿ' | 'ŷ' | 'ȳ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        c => c,
    }).collect()
}

pub fn to_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Can every part of the path be created in Windows?
pub fn windows_name(p: &str) -> bool {
    p.split('/').all(|c| {
        let stem = c.split('.').next().unwrap().trim_end().to_ascii_uppercase();
        let dev = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit());
        !dev && !c.ends_with(['.', ' ']) && !c.contains(|x: char| x < ' ' || "<>:\"|?*".contains(x))
    })
}

pub fn parse_key(s: &str) -> anyhow::Result<[u8; 32]> {
    let h = blake3::Hash::from_hex(s.trim()).map_err(|_| anyhow::anyhow!("the key must have 64 hexadecimal characters"))?;
    Ok(*h.as_bytes())
}

/// Durably saves many files with a single flush of the disk cache. `write_out` is called for every file, `barrier`
/// once at the end.
#[cfg(windows)]
pub fn write_out(f: &File) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    #[link(name = "ntdll")]
    extern "system" {
        fn NtFlushBuffersFileEx(h: *mut core::ffi::c_void, flags: u32, params: *mut core::ffi::c_void, len: u32, io: *mut [usize; 2]) -> i32;
    }
    const FLUSH_FLAGS_NO_SYNC: u32 = 2; // write to the disk, but do not wait for its cache
    let mut status = [0usize; 2];
    // SAFETY: the handle is valid throughout the call, and `status` has the layout of IO_STATUS_BLOCK.
    let r = unsafe { NtFlushBuffersFileEx(f.as_raw_handle(), FLUSH_FLAGS_NO_SYNC, std::ptr::null_mut(), 0, &mut status) };
    if r < 0 { f.sync_all() } else { Ok(()) }
}
#[cfg(not(windows))]
pub fn write_out(f: &File) -> io::Result<()> {
    f.sync_all()
}

/// On other systems `write_out` already is a full fsync.
pub fn barrier(dir: &std::path::Path) -> io::Result<()> {
    if cfg!(windows) {
        let p = dir.join("barrier");
        let f = File::create(&p)?;
        pwrite(&f, b"x", 0)?;
        f.sync_all()?;
    }
    Ok(())
}

/// The permanent identifier of a file in the file system; moves do not change it. 0 = unknown.
#[cfg(windows)]
pub fn file_id(f: &File) -> i64 {
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetFileInformationByHandle(h: *mut core::ffi::c_void, info: *mut [u32; 13]) -> i32;
    }
    let mut b = [0u32; 13]; // the layout of BY_HANDLE_FILE_INFORMATION; the file index is the last two fields
    // SAFETY: the handle is valid and the buffer has exactly the size of the structure.
    let ok = unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut b) } != 0;
    if ok { ((b[11] as u64) << 32 | b[12] as u64) as i64 } else { 0 }
}
#[cfg(unix)]
pub fn file_id(f: &File) -> i64 {
    f.metadata().map_or(0, |m| std::os::unix::fs::MetadataExt::ino(&m) as i64)
}

/// The identifier of a file whose metadata we already have.
pub fn path_id(p: &std::path::Path, m: &Metadata) -> i64 {
    #[cfg(unix)]
    return {
        let _ = p;
        std::os::unix::fs::MetadataExt::ino(m) as i64
    };
    #[cfg(not(unix))]
    {
        let _ = m;
        open_meta(p).map_or(0, |f| file_id(&f))
    }
}

/// The identifiers of all files of a folder at once; opening each of them would be many times slower on Windows.
#[cfg(windows)]
pub fn dir_ids(dir: &std::path::Path) -> std::collections::HashMap<std::ffi::OsString, i64> {
    use std::os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle};
    #[link(name = "kernel32")]
    extern "system" {
        fn GetFileInformationByHandleEx(h: *mut core::ffi::c_void, class: i32, buf: *mut core::ffi::c_void, len: u32) -> i32;
    }
    const FILE_LIST_DIRECTORY: u32 = 1;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_ID_BOTH_DIRECTORY_INFO: i32 = 10;
    let mut out = std::collections::HashMap::new();
    let Ok(f) = File::options().access_mode(FILE_LIST_DIRECTORY).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(dir) else { return out };
    let mut buf = vec![0u64; 8192]; // u64, because the structures need alignment to 8 bytes
    loop {
        // SAFETY: the handle is valid and the length matches the buffer.
        let ok = unsafe { GetFileInformationByHandleEx(f.as_raw_handle(), FILE_ID_BOTH_DIRECTORY_INFO, buf.as_mut_ptr().cast(), 65536) };
        if ok == 0 {
            return out; // the end of the list, or a file system without identifiers
        }
        let b: Vec<u8> = buf.iter().flat_map(|x| x.to_ne_bytes()).collect();
        let u32_at = |i: usize| u32::from_ne_bytes(b[i..i + 4].try_into().unwrap()) as usize;
        let mut at = 0;
        loop {
            // The layout of FILE_ID_BOTH_DIR_INFO: name length 60, FileId 96, name 104.
            let name: Vec<u16> = b[at + 104..at + 104 + u32_at(at + 60)].chunks(2).map(|c| u16::from_ne_bytes([c[0], c[1]])).collect();
            out.insert(std::ffi::OsString::from_wide(&name), i64::from_ne_bytes(b[at + 96..at + 104].try_into().unwrap()));
            match u32_at(at) {
                0 => break,
                next => at += next,
            }
        }
    }
}

/// File time ticks every few to a dozen or so ms. Before reading we wait until the current tick passes: every write
/// after the read then gets a different time and is noticed.
pub fn settle(mtime: i64) {
    const TICK: Duration = Duration::from_millis(20);
    if let Ok(age) = SystemTime::now().duration_since(from_ns(mtime)) {
        if age < TICK {
            std::thread::sleep(TICK - age);
        }
    }
}

/// Opens a file only for its metadata, without access to the content.
pub fn open_meta(p: &std::path::Path) -> io::Result<File> {
    let mut o = std::fs::OpenOptions::new();
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::access_mode(&mut o, 0);
    #[cfg(unix)]
    o.read(true);
    o.open(p)
}

/// A parallel `map` in which one folder is always handled by one thread.
///
/// With several threads moving files into the same folder NTFS slows down dozens of times (measured: 2000 files in
/// 13.5 s instead of 0.4 s).
pub fn par_by_dir<T: Sync, R: Send>(items: &[T], path: impl Fn(&T) -> &str, f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    use rayon::prelude::*;
    let mut dirs: std::collections::HashMap<&str, Vec<usize>> = Default::default();
    for (i, x) in items.iter().enumerate() {
        dirs.entry(path(x).rsplit_once('/').map_or("", |p| p.0)).or_default().push(i);
    }
    let dirs: Vec<Vec<usize>> = dirs.into_values().collect();
    let mut out: Vec<(usize, R)> =
        dirs.par_iter().with_max_len(1).flat_map_iter(|d| d.iter().map(|&i| (i, f(&items[i])))).collect();
    out.sort_unstable_by_key(|x| x.0);
    out.into_iter().map(|x| x.1).collect()
}

/// With BROC_TRACE set, prints the time since the previous stage.
pub fn trace(stage: &str) {
    use std::sync::{LazyLock, Mutex};
    static LAST: LazyLock<Option<Mutex<std::time::Instant>>> =
        LazyLock::new(|| std::env::var_os("BROC_TRACE").map(|_| Mutex::new(std::time::Instant::now())));
    if let Some(l) = &*LAST {
        let mut l = l.lock().unwrap();
        eprintln!("{:8.1} ms  {stage}", l.elapsed().as_secs_f64() * 1e3);
        *l = std::time::Instant::now();
    }
}

/// A human-readable size, the same as in the panel.
pub fn size(b: u64) -> String {
    if b < 1000 {
        return format!("{b} B");
    }
    let (mut v, mut unit) = (b as f64 / 1e3, "KB");
    for u in ["MB", "GB", "TB"] {
        if v < 999.5 {
            break;
        }
        (v, unit) = (v / 1e3, u);
    }
    let s = if v < 9.95 { format!("{v:.1}") } else { format!("{v:.0}") };
    format!("{} {unit}", s.trim_end_matches(".0").replace('.', crate::i18n::Lang::own().comma()))
}

/// The name of this computer, without the domain.
pub fn computer_name() -> String {
    let var = |n: &str| std::env::var(n).ok();
    let file = || std::fs::read_to_string("/proc/sys/kernel/hostname").ok();
    let ask = || std::process::Command::new("hostname").output().ok().and_then(|o| String::from_utf8(o.stdout).ok());
    let all = var("COMPUTERNAME").or_else(|| var("HOSTNAME")).or_else(file).or_else(ask).unwrap_or_default();
    all.trim().split('.').next().filter(|n| !n.is_empty()).unwrap_or("device").into()
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn directory_listing_gives_the_same_ids() {
        let d = tempfile::tempdir().unwrap();
        for i in 0..1000 {
            std::fs::write(d.path().join(format!("file ąę {i} {}", "x".repeat(i % 90))), "").unwrap();
        }
        let ids = dir_ids(d.path());
        for e in std::fs::read_dir(d.path()).unwrap().flatten() {
            let id = path_id(&e.path(), &e.metadata().unwrap());
            assert!(id != 0 && ids[&e.file_name()] == id);
        }
    }
}
