use super::super::settings::dir;
use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};

const SOCKET: &str = "tray.sock";
const LOCK: &str = "tray.lock";

#[cfg(target_os = "macos")]
pub(super) fn start_with_system(tray: Option<&Path>) -> Result<()> {
    let p = settings::home().join("Library/LaunchAgents/io.github.damiankozuszek.broccolino.plist");
    let text = tray.map(|t| format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>io.github.damiankozuszek.broccolino</string>
	<key>ProgramArguments</key>
	<array>
		<string>{}</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>ProcessType</key>
	<string>Interactive</string>
</dict>
</plist>
"#,
        explorer::xml(&t.to_string_lossy())
    ));
    replace(&p, text.as_deref())
}

#[cfg(not(target_os = "macos"))]
pub(super) fn start_with_system(tray: Option<&Path>) -> Result<()> {
    let p = settings::xdg("XDG_CONFIG_HOME", ".config").join("autostart/broccolino.desktop");
    let text = tray.map(|t| format!("[Desktop Entry]\nType=Application\nName=Broccolino\nIcon=broccolino\nExec={}\nX-GNOME-Autostart-enabled=true\n", explorer::exec(t)));
    replace(&p, text.as_deref())
}

/// Writes the file, or removes it when there is no text.
pub(crate) fn replace(p: &Path, text: Option<&str>) -> Result<()> {
    match text {
        Some(t) => {
            std::fs::create_dir_all(p.parent().context("no folder")?)?;
            std::fs::write(p, t).with_context(|| format!("cannot write {}", p.display()))
        }
        None => match std::fs::remove_file(p) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        },
    }
}

/// Programs started together with the desktop need one.
#[cfg(not(target_os = "macos"))]
pub(super) fn check_desktop() -> Result<()> {
    anyhow::ensure!(has_desktop(), "this computer has no desktop; use the systemd service described in the manual");
    Ok(())
}

#[cfg(target_os = "macos")]
pub(super) fn check_desktop() -> Result<()> {
    Ok(())
}

/// Whether there is a screen to show windows on.
pub fn has_desktop() -> bool {
    cfg!(target_os = "macos") || ["DISPLAY", "WAYLAND_DISPLAY"].iter().any(|v| std::env::var_os(v).is_some_and(|v| !v.is_empty()))
}

fn call() -> Option<UnixStream> {
    UnixStream::connect(dir().join(SOCKET)).ok()
}

pub fn running() -> bool {
    call().is_some()
}

/// Passes an order to the running program; `false` when there is none.
pub fn ask(order: &Order) -> Result<bool> {
    let Some(mut s) = call() else { return Ok(false) };
    let line = match order {
        Order::Open => serde_json::json!(["open"]),
        Order::Stop => serde_json::json!(["stop"]),
        Order::Window(verb, file) => serde_json::json!(["window", VERBS[*verb], file]),
    };
    // Before the order, because macOS refuses it when the other side has already answered and closed.
    s.set_read_timeout(Some(Duration::from_secs(10)))?;
    writeln!(s, "{line}")?;
    // The order has been passed, so a slow answer is not a reason to carry it out here as well.
    let _ = s.read_to_end(&mut Vec::new());
    Ok(true)
}

/// Closes the running program and waits until it lets go of the folders.
pub fn stop() -> Result<()> {
    let end = Instant::now() + Duration::from_secs(10);
    if matches!(ask(&Order::Stop), Ok(false)) {
        return Ok(());
    }
    while claim()?.is_none() {
        if Instant::now() > end {
            bail!("Broccolino running in the background does not want to close; quit it from its icon");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

pub(super) fn detach(c: &mut std::process::Command) {
    std::os::unix::process::CommandExt::process_group(c, 0);
}

/// The right to be the only running program; it lasts as long as this value.
pub struct Claim(#[allow(dead_code)] File);

/// `None` when another one is running.
pub fn claim() -> Result<Option<Claim>> {
    std::fs::create_dir_all(dir())?;
    let f = File::create(dir().join(LOCK))?;
    Ok(f.try_lock().is_ok().then(|| Claim(f)))
}

impl Claim {
    /// Calls `f` with every order from other programs.
    pub fn listen(&self, f: impl Fn(Order) + Send + 'static) -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let p = dir().join(SOCKET);
        let _ = std::fs::remove_file(&p); // left by a program that was killed
        let l = UnixListener::bind(&p).with_context(|| format!("cannot create {}", p.display()))?;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600))?;
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
                let mut line = String::new();
                let _ = BufReader::new(&s).take(1 << 16).read_line(&mut line);
                let Some(o) = parse(&line) else { continue };
                if o == Order::Stop {
                    std::mem::forget(s); // closes with the program, which tells the other side that we are gone
                }
                f(o);
            }
        });
        Ok(())
    }
}

fn parse(line: &str) -> Option<Order> {
    let v: Vec<String> = serde_json::from_str(line).ok()?;
    match &v.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["open"] => Some(Order::Open),
        ["stop"] => Some(Order::Stop),
        ["window", verb, file] => Some(Order::Window(VERBS.iter().position(|v| v == verb)?, file.into())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_are_read() {
        assert_eq!(parse("[\"window\",\"versions\",\"/a b/ż\"]\n"), Some(Order::Window(1, "/a b/ż".into())));
        assert_eq!(parse("[\"stop\"]"), Some(Order::Stop));
        assert_eq!(parse("[\"window\",\"else\",\"/a\"]"), None);
        assert_eq!(parse("junk"), None);
    }
}
