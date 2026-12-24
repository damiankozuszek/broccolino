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
    getrandom::getrandom(&mut b).expect("brak systemowego źródła losowości");
    b
}

pub fn to_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn parse_key(s: &str) -> anyhow::Result<[u8; 32]> {
    let h = blake3::Hash::from_hex(s.trim()).map_err(|_| anyhow::anyhow!("klucz musi mieć 64 znaki szesnastkowe"))?;
    Ok(*h.as_bytes())
}

/// Trwały zapis wielu plików jednym opróżnieniem pamięci podręcznej dysku.
/// `write_out` woła się dla każdego pliku, `barrier` raz na końcu.
#[cfg(windows)]
pub fn write_out(f: &File) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    #[link(name = "ntdll")]
    extern "system" {
        fn NtFlushBuffersFileEx(h: *mut core::ffi::c_void, flags: u32, params: *mut core::ffi::c_void, len: u32, io: *mut [usize; 2]) -> i32;
    }
    const FLUSH_FLAGS_NO_SYNC: u32 = 2; // zapisz na dysk, ale nie czekaj na jego cache
    let mut status = [0usize; 2];
    // SAFETY: uchwyt jest ważny przez całe wywołanie, a `status` ma układ IO_STATUS_BLOCK.
    let r = unsafe { NtFlushBuffersFileEx(f.as_raw_handle(), FLUSH_FLAGS_NO_SYNC, std::ptr::null_mut(), 0, &mut status) };
    if r < 0 { f.sync_all() } else { Ok(()) }
}
#[cfg(not(windows))]
pub fn write_out(f: &File) -> io::Result<()> {
    f.sync_all()
}

/// Na innych systemach `write_out` jest już pełnym fsync.
pub fn barrier(dir: &std::path::Path) -> io::Result<()> {
    if cfg!(windows) {
        let p = dir.join("barrier");
        let f = File::create(&p)?;
        pwrite(&f, b"x", 0)?;
        f.sync_all()?;
    }
    Ok(())
}
