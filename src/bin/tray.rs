//! The desktop program: it synchronizes folders in the background, with an icon in the notification area. Without a
//! connected folder it shows the window for connecting; folders can also be set with `broc autostart`.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(not(windows))]
use broccolino::client::autostart;
use broccolino::client::autostart::{ask, stop, Order, VERBS};
use broccolino::client::settings::{folders, remember, use_language};
use broccolino::gui::{self, service, Notice};
use broccolino::i18n::{error, fill};
use std::path::{Path, PathBuf};

fn message(text: String) {
    eprintln!("{text}");
    let _ = gui::run(false, || gui::show(|| Notice(text)));
}

fn not_disconnected(e: anyhow::Error) -> String {
    fill("The folder could not be disconnected: {}", &[&error(&e)])
}

fn main() {
    use_language();
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let mut problem = None;
    match args.first().and_then(|a| a.to_str()) {
        Some("--version") => return println!("broc-tray {}", broccolino::VERSION),
        // For the installer: let go of the files of the program before they are replaced.
        Some("--stop") => std::process::exit(stop().is_err() as i32),
        Some("--uninstall") => {
            match stop().and_then(|_| folders()).and_then(|v| v.iter().try_for_each(|f| service::forget(f))) {
                Err(e) => message(not_disconnected(e)),
                Ok(()) => drop(remember(None)),
            }
            return;
        }
        Some("--leave") if args.len() == 2 => problem = stop().and_then(|_| service::forget(Path::new(&args[1]))).err(),
        Some("--window") if args.len() > 2 => {
            let Some(verb) = VERBS.iter().position(|v| args[1] == *v) else { return };
            let files: Vec<PathBuf> = args[2..].iter().filter_map(|f| std::path::absolute(f).ok()).collect();
            let passed = files.iter().take_while(|f| ask(&Order::Window(verb, f.to_path_buf())).unwrap_or(false)).count();
            if passed == 0 {
                if let Err(e) = gui::run(false, || service::window_for(verb, files)) {
                    eprintln!("{}", error(&e));
                }
            }
            return;
        }
        _ => {}
    }
    let first = || {
        let list = folders().unwrap_or_default();
        if list.is_empty() {
            service::setup(None);
        }
        service::refresh_menus(list.clone());
        list.into_iter().for_each(service::add_folder);
        if let Some(e) = problem {
            let text = not_disconnected(e);
            gui::show(|| Notice(text));
        }
    };
    if let Err(e) = run(first) {
        eprintln!("{}", error(&e));
        std::process::exit(1);
    }
    // Stopping at any moment is safe: the next start finishes the work.
    std::process::exit(0);
}

#[cfg(windows)]
fn run(first: impl FnOnce()) -> anyhow::Result<()> {
    if ask(&Order::Open)? {
        return Ok(());
    }
    gui::run(true, first)
}

#[cfg(not(windows))]
fn run(first: impl FnOnce()) -> anyhow::Result<()> {
    let Some(claim) = autostart::claim()? else {
        ask(&Order::Open)?;
        return Ok(());
    };
    claim.listen(service::pass_on)?;
    if autostart::has_desktop() {
        return gui::run(true, first);
    }
    let list = folders()?;
    anyhow::ensure!(!list.is_empty(), "there is no folder to synchronize; use `broc init` and then `broc autostart`");
    list.into_iter().for_each(service::add_folder);
    loop {
        std::thread::park();
    }
}
