//! Folders synchronized in the background and starting `broc-tray` together with the system.
use super::*;
use std::time::{Duration, Instant};
#[cfg(not(windows))]
#[path = "autostart_unix.rs"]
mod sys;
#[cfg(windows)]
#[path = "autostart_windows.rs"]
mod sys;
pub use settings::folders;
pub use sys::*;

/// The windows that can be opened from a file manager, and after them those of the whole account, which get a folder
/// instead of a file.
pub const VERBS: [&str; 5] = ["share", "versions", "changes", "shares", "trash"];

/// What can be asked of the running program.
#[derive(Debug, PartialEq)]
pub enum Order {
    /// Somebody started the program again, e.g. from the menu of applications.
    Open,
    Window(usize, PathBuf),
    Stop,
}

/// The program with the icon, next to this one.
pub fn tray_program() -> Result<PathBuf> {
    Ok(std::env::current_exe()?.with_file_name(format!("broc-tray{}", std::env::consts::EXE_SUFFIX)))
}

/// Saves the list and makes the program `tray` start with the system, or stops that when the list is empty.
pub fn save(folders: &[PathBuf], tray: &Path) -> Result<()> {
    settings::save_folders(folders)?;
    sys::start_with_system((!folders.is_empty()).then_some(tray))?;
    explorer::register(folders, tray)
}

pub(super) fn detach(c: &mut std::process::Command) {
    sys::detach(c)
}

fn start(tray: &Path) -> Result<()> {
    use std::process::{Command, Stdio};
    let mut c = Command::new(tray);
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    sys::detach(&mut c);
    c.spawn().with_context(|| format!("cannot start {}", tray.display()))?;
    let end = Instant::now() + Duration::from_secs(10);
    while !running() {
        if Instant::now() > end {
            bail!("the background program did not start");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// Adds a folder to those synchronized in the background or removes it from them.
pub fn set(folder: &Path, on: bool) -> Result<()> {
    let tray = tray_program()?;
    let folder = std::path::absolute(folder)?;
    let mut all = folders()?;
    let known = |f: &PathBuf| if CASE_INSENSITIVE { f.as_os_str().eq_ignore_ascii_case(folder.as_os_str()) } else { *f == folder };
    if !on && !all.iter().any(known) {
        bail!("{} is not synchronized in the background", folder.display());
    }
    if on && !tray.exists() {
        bail!("the program {} is missing", tray.display());
    }
    if on {
        sys::check_desktop()?;
    }
    stop()?;
    // Checked before saving, but the old folders have to go on working after an error too.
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
