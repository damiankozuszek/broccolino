//! Showing folders, files and pages in the programs of the system.
use super::*;
use std::process::Command;

/// Runs the program and collects its result in the background, so that no dead process is left behind.
#[allow(dead_code)]
fn run(c: &mut Command) -> Result<()> {
    use std::process::Stdio;
    let mut child = c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().with_context(|| format!("cannot start {}", c.get_program().to_string_lossy()))?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// A page in the default browser.
pub fn page(url: &str) -> Result<()> {
    #[cfg(windows)]
    return browser::open(url);
    #[cfg(target_os = "macos")]
    return run(Command::new("open").arg(url));
    #[cfg(not(any(windows, target_os = "macos")))]
    return run(Command::new("xdg-open").arg(url));
}

/// A folder in the file manager, or a file in its program. Always as a separate process: a system call could wait for
/// an answer from the virtual drive, which we ourselves serve.
pub fn path(p: &Path) -> Result<()> {
    #[cfg(windows)]
    return Command::new("explorer.exe").arg(p).spawn().map(drop).context("cannot start explorer.exe");
    #[cfg(target_os = "macos")]
    return run(Command::new("open").arg(p));
    #[cfg(not(any(windows, target_os = "macos")))]
    return run(Command::new("xdg-open").arg(p));
}

/// The folder with this file selected.
pub fn reveal(p: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let p = p.to_string_lossy().replace('/', "\\");
        Command::new("explorer.exe").raw_arg(format!("/select,\"{p}\"")).spawn().map(drop).context("cannot start explorer.exe")
    }
    #[cfg(target_os = "macos")]
    return run(Command::new("open").arg("-R").arg(p));
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        // All large file managers answer to this; without one the folder alone has to do.
        let uri: String = p.to_string_lossy().bytes().map(|b| if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
        let shown = Command::new("dbus-send").args(["--session", "--print-reply", "--dest=org.freedesktop.FileManager1", "--type=method_call", "/org/freedesktop/FileManager1", "org.freedesktop.FileManager1.ShowItems"]).arg(format!("array:string:file://{}", uri.replace(',', "%2C"))).arg("string:").output();
        if shown.is_ok_and(|o| o.status.success()) {
            return Ok(());
        }
        path(p.parent().unwrap_or(p))
    }
}

/// A short message in the corner of the screen. Windows shows such messages itself, from the icon.
#[cfg(not(windows))]
pub fn notify(text: &str) {
    #[cfg(target_os = "macos")]
    let _ = run(Command::new("osascript").args(["-e", "on run a\ndisplay notification (item 1 of a) with title \"Broccolino\"\nend run", "--", text]));
    #[cfg(not(target_os = "macos"))]
    let _ = run(Command::new("notify-send").args(["--app-name=Broccolino", "--icon=broccolino", "--", "Broccolino", text]));
}
