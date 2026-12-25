//! Lista folderów synchronizowanych w tle i uruchamianie `broc-tray` razem z Windows.
use super::*;
use std::ptr::{null, null_mut};
use std::time::Duration;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Console::*;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const WINDOW: &str = "BroccolinoTray";
const SETTINGS: &str = "Software\\Broccolino";
const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn check(code: WIN32_ERROR) -> Result<()> {
    match code {
        ERROR_SUCCESS => Ok(()),
        e => Err(std::io::Error::from_raw_os_error(e as i32)).context("rejestr Windows"),
    }
}

/// Lista tekstów w rejestrze. Pusta usuwa wartość.
pub(super) fn write(key: &str, name: &str, kind: REG_VALUE_TYPE, items: &[String]) -> Result<()> {
    let (key, name) = (wide(key), wide(name));
    unsafe {
        if items.is_empty() {
            return match RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) {
                ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(()),
                e => check(e),
            };
        }
        let mut b: Vec<u16> = items.iter().flat_map(|s| wide(s)).collect();
        if kind == REG_MULTI_SZ {
            b.push(0);
        }
        check(RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), kind, b.as_ptr().cast(), b.len() as u32 * 2))
    }
}

fn read(key: &str, name: &str) -> Result<Vec<String>> {
    let (key, name) = (wide(key), wide(name));
    let mut b = vec![0u16; 32768];
    let mut n = b.len() as u32 * 2;
    unsafe {
        match RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_MULTI_SZ, null_mut(), b.as_mut_ptr().cast(), &mut n) {
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => return Ok(vec![]),
            e => check(e)?,
        }
    }
    Ok(b[..n as usize / 2].split(|c| *c == 0).filter(|s| !s.is_empty()).map(String::from_utf16_lossy).collect())
}

#[cfg(test)]
pub(super) fn read_text(key: &str, name: &str) -> Result<Option<String>> {
    let (key, name) = (wide(key), wide(name));
    let mut b = vec![0u16; 8192];
    let mut n = b.len() as u32 * 2;
    match unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, null_mut(), b.as_mut_ptr().cast(), &mut n) } {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
        e => check(e).map(|_| Some(String::from_utf16_lossy(&b[..n as usize / 2 - 1]))),
    }
}

/// Ostatnio podany adres serwera i e-mail, żeby po odłączeniu nie wpisywać ich od nowa.
pub fn last_login() -> (String, String) {
    let one = |n: &str| read(SETTINGS, n).ok().and_then(|v| v.into_iter().next()).unwrap_or_default();
    (one("Server"), one("Email"))
}

/// Zapamiętuje je, a `None` wymazuje.
pub fn remember(login: Option<(&str, &str)>) -> Result<()> {
    let list = |s: Option<&str>| s.map(|s| vec![s.to_string()]).unwrap_or_default();
    write(SETTINGS, "Server", REG_MULTI_SZ, &list(login.map(|l| l.0)))?;
    write(SETTINGS, "Email", REG_MULTI_SZ, &list(login.map(|l| l.1)))
}

/// Foldery synchronizowane w tle.
pub fn folders() -> Result<Vec<PathBuf>> {
    Ok(read(SETTINGS, "Folders")?.into_iter().map(PathBuf::from).collect())
}

pub fn save(folders: &[PathBuf], tray: &Path) -> Result<()> {
    let text: Option<Vec<String>> = folders.iter().map(|f| f.to_str().map(String::from)).collect();
    let text = text.context("nazwa spoza Unicode")?;
    write(SETTINGS, "Folders", REG_MULTI_SZ, &text)?;
    let run = if text.is_empty() { vec![] } else { vec![format!("\"{}\"", tray.display())] };
    write(RUN, "Broccolino", REG_SZ, &run)?;
    explorer::register(folders, tray)
}

pub fn window() -> HWND {
    unsafe { FindWindowW(wide(WINDOW).as_ptr(), null()) }
}

/// Zamyka działający program w tle i czeka, aż zwolni foldery.
pub fn stop() -> Result<()> {
    let w = window();
    if w.is_null() {
        return Ok(());
    }
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(w, &mut pid);
        let p = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        PostMessageW(w, WM_CLOSE, 0, 0);
        if !p.is_null() {
            let r = WaitForSingleObject(p, 10_000);
            CloseHandle(p);
            if r != WAIT_OBJECT_0 {
                bail!("działający w tle Broccolino nie chce się zamknąć; zakończ go z ikony przy zegarze");
            }
        }
    }
    Ok(())
}

fn start(tray: &Path) -> Result<()> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    // Program w tle nie może odziedziczyć naszego wyjścia: kto czeka na jego koniec, czekałby bez końca.
    for h in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        unsafe { SetHandleInformation(GetStdHandle(h), HANDLE_FLAG_INHERIT, 0) };
    }
    let mut c = Command::new(tray);
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(CREATE_NEW_PROCESS_GROUP);
    c.spawn().with_context(|| format!("nie można uruchomić {}", tray.display()))?;
    let end = std::time::Instant::now() + Duration::from_secs(10);
    while window().is_null() {
        if std::time::Instant::now() > end {
            bail!("program działający w tle nie wystartował");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// Dodaje folder do synchronizowanych w tle albo go z nich usuwa.
pub fn set(folder: &Path, on: bool) -> Result<()> {
    let tray = std::env::current_exe()?.with_file_name("broc-tray.exe");
    let folder = std::path::absolute(folder)?;
    let mut all = folders()?;
    let known = |f: &PathBuf| f.as_os_str().eq_ignore_ascii_case(folder.as_os_str());
    if !on && !all.iter().any(known) {
        bail!("{} nie jest synchronizowany w tle", folder.display());
    }
    if on && !tray.exists() {
        bail!("brakuje programu {}", tray.display());
    }
    stop()?;
    // Sprawdzenie przed zapisaniem, ale stare foldery mają działać dalej także po błędzie.
    let checked = if on { Client::open(&folder).map(drop) } else { Ok(()) };
    let saved = checked.and_then(|_| {
        all.retain(|f| !known(f));
        if on {
            all.push(folder.clone());
        }
        save(&all, &tray)
    });
    if !folders()?.is_empty() {
        start(&tray)?;
    }
    saved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_roundtrip() {
        let key = format!("Software\\BroccolinoTest{}", std::process::id());
        let v = vec!["C:\\Moje pliki".to_string(), "D:\\Żółć 🥦".into()];
        assert!(read(&key, "x").unwrap().is_empty());
        write(&key, "x", REG_MULTI_SZ, &v).unwrap();
        assert_eq!(read(&key, "x").unwrap(), v);
        write(&key, "x", REG_MULTI_SZ, &[]).unwrap();
        write(&key, "x", REG_MULTI_SZ, &[]).unwrap();
        assert!(read(&key, "x").unwrap().is_empty());
        unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, wide(&key).as_ptr()) };
    }
}
