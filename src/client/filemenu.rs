//! "Share" and "Previous versions" in the menus of file managers: Files (Nautilus), Nemo and Dolphin on Linux, Finder
//! on macOS. They are shown for all files, because these programs cannot ask whether a file lies in a connected folder.
use super::*;
use crate::i18n::tr;
#[cfg(not(target_os = "macos"))]
use autostart::replace;

const ITEMS: [(&str, &str); 2] = [("share", "Share"), ("versions", "Previous versions")];

/// Installs the menus, and removes them when no folder is connected.
pub fn register(folders: &[PathBuf], tray: &Path) -> Result<()> {
    register_in(&place(), (!folders.is_empty()).then_some(tray))
}

#[cfg(target_os = "macos")]
fn place() -> PathBuf {
    settings::home().join("Library/Services")
}

#[cfg(not(target_os = "macos"))]
fn place() -> PathBuf {
    settings::xdg("XDG_DATA_HOME", ".local/share")
}

/// A text inside single quotes for a shell.
fn quoted(p: &Path) -> String {
    format!("'{}'", p.to_string_lossy().replace('\'', "'\\''"))
}

/// A program in the `Exec` line of a `.desktop` file.
#[cfg(not(target_os = "macos"))]
pub fn exec(p: &Path) -> String {
    let mut out = String::from("\"");
    for c in p.to_string_lossy().chars() {
        match c {
            '\\' => out.push_str("\\\\\\\\"),
            '"' | '`' | '$' => out.extend(['\\', '\\', c]),
            '%' => out.push_str("%%"),
            c => out.push(c),
        }
    }
    out + "\""
}

#[cfg(not(target_os = "macos"))]
fn register_in(base: &Path, tray: Option<&Path>) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    const MARK: &str = "# Written by Broccolino";
    let run = |p: &Path, text: Option<String>| -> Result<()> {
        replace(p, text.as_deref())?;
        if text.is_some() {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755))?;
        }
        Ok(())
    };
    // The name of a script is what the menu shows, so after a change of the language the old ones have to go.
    let scripts = base.join("nautilus/scripts/Broccolino");
    for e in std::fs::read_dir(&scripts).into_iter().flatten().flatten() {
        if std::fs::read_to_string(e.path()).is_ok_and(|t| t.contains(MARK)) {
            std::fs::remove_file(e.path())?;
        }
    }
    let _ = std::fs::remove_dir(&scripts); // only when empty
    for (verb, label) in ITEMS {
        let label = tr(label);
        let script = tray.map(|t| format!("#!/bin/sh\n{MARK}\nprintf '%s' \"$NAUTILUS_SCRIPT_SELECTED_FILE_PATHS\" | while IFS= read -r f || [ -n \"$f\" ]; do\n\t[ -n \"$f\" ] && {} --window {verb} \"$f\" &\ndone\n", quoted(t)));
        if script.is_some() {
            run(&scripts.join(&label), script)?;
        }
        let action = tray.map(|t| format!("[Nemo Action]\nName={label}\nComment=Broccolino\nIcon-Name=broccolino\nExec={} --window {verb} %F\nSelection=notnone\nExtensions=any;\nQuote=double\n", exec(t)));
        replace(&base.join(format!("nemo/actions/broccolino-{verb}.nemo_action")), action.as_deref())?;
    }
    let menu = tray.map(|t| {
        let mut m = "[Desktop Entry]\nType=Service\nMimeType=all/all;\nActions=share;versions;\nX-KDE-Submenu=Broccolino\nIcon=broccolino\n".to_string();
        for (verb, label) in ITEMS {
            m += &format!("\n[Desktop Action {verb}]\nName={}\nIcon=broccolino\nExec={} --window {verb} %F\n", tr(label), exec(t));
        }
        m
    });
    run(&base.join("kio/servicemenus/broccolino.desktop"), menu)
}

#[cfg(target_os = "macos")]
pub fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// A Quick Action, the same as those created in Automator.
#[cfg(target_os = "macos")]
fn register_in(base: &Path, tray: Option<&Path>) -> Result<()> {
    const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n";
    for (verb, label) in ITEMS {
        let dir = base.join(format!("Broccolino {verb}.workflow"));
        if dir.exists() {
            std::fs::remove_dir_all(&dir)?;
        }
        let Some(tray) = tray else { continue };
        let command = format!("for f in \"$@\"; do {} --window {verb} \"$f\" & done; wait", quoted(tray));
        std::fs::create_dir_all(dir.join("Contents"))?;
        let info = format!("{HEAD}<dict><key>NSServices</key><array><dict><key>NSMenuItem</key><dict><key>default</key><string>Broccolino: {}</string></dict><key>NSMessage</key><string>runWorkflowAsService</string><key>NSRequiredContext</key><dict><key>NSApplicationIdentifier</key><string>com.apple.finder</string></dict><key>NSSendFileTypes</key><array><string>public.item</string></array></dict></array></dict></plist>\n", xml(&tr(label)));
        std::fs::write(dir.join("Contents/Info.plist"), info)?;
        std::fs::write(dir.join("Contents/document.wflow"), format!("{HEAD}{}</plist>\n", include_str!("quick_action.xml").replace("<string>COMMAND</string>", &format!("<string>{}</string>", xml(&command)))))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menus_are_written_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let count = || {
            let mut n = 0;
            let mut left = vec![dir.path().to_path_buf()];
            while let Some(d) = left.pop() {
                for e in std::fs::read_dir(d).unwrap().flatten() {
                    if e.path().is_dir() { left.push(e.path()) } else { n += 1 }
                }
            }
            n
        };
        register_in(dir.path(), Some(Path::new("/opt/it's $1/broc-tray"))).unwrap();
        register_in(dir.path(), Some(Path::new("/opt/it's $1/broc-tray"))).unwrap();
        assert_eq!(count(), if cfg!(target_os = "macos") { 4 } else { 5 });
        register_in(dir.path(), None).unwrap();
        register_in(dir.path(), None).unwrap();
        assert_eq!(count(), 0);
    }

    /// Runs the menu entry the way the file manager would.
    #[test]
    fn menu_starts_the_program() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (fake, out) = (dir.path().join("it's a tray"), dir.path().join("out"));
        std::fs::write(&fake, format!("#!/bin/sh\necho \"$1|$2|$3\" >> '{}'\n", out.display())).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let base = dir.path().join("menus");
        register_in(&base, Some(&fake)).unwrap();
        let file = dir.path().join("a b.txt");
        std::fs::write(&file, "x").unwrap();
        #[cfg(target_os = "macos")]
        let mut c = {
            let mut c = std::process::Command::new("automator");
            c.arg("-i").arg(&file).arg(base.join("Broccolino share.workflow"));
            c
        };
        #[cfg(not(target_os = "macos"))]
        let mut c = {
            let mut c = std::process::Command::new(base.join("nautilus/scripts/Broccolino").join(tr("Share")));
            c.env("NAUTILUS_SCRIPT_SELECTED_FILE_PATHS", format!("{}\n", file.display()));
            c
        };
        let r = c.output().unwrap();
        assert!(r.status.success(), "{r:?}");
        let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !out.exists() && std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(std::fs::read_to_string(out).unwrap().trim(), format!("--window|share|{}", file.display()));
    }
}
