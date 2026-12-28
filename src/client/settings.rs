//! Settings of the desktop program: in the Windows registry, elsewhere in a file in the folder for settings.
use super::*;
use crate::i18n::Lang;

/// Lists of texts under these names: `Folders`, `Server`, `Email`, `Language`, `Skip`.
fn read(name: &str) -> Result<Vec<String>> {
    sys::read(name)
}

fn write(name: &str, items: &[String]) -> Result<()> {
    sys::write(name, items)
}

fn one(name: &str) -> String {
    read(name).ok().and_then(|v| v.into_iter().next()).unwrap_or_default()
}

/// The last server address and e-mail, so that they need not be typed again after disconnecting.
pub fn last_login() -> (String, String) {
    (one("Server"), one("Email"))
}

/// Remembers them, and `None` erases.
pub fn remember(login: Option<(&str, &str)>) -> Result<()> {
    let list = |s: Option<&str>| s.map(|s| vec![s.to_string()]).unwrap_or_default();
    write("Server", &list(login.map(|l| l.0)))?;
    write("Email", &list(login.map(|l| l.1)))
}

/// The version the user does not want to install.
pub fn skipped() -> String {
    one("Skip")
}

pub fn skip(version: &str) -> Result<()> {
    write("Skip", &[version.to_string()])
}

/// Folders synchronized in the background.
pub fn folders() -> Result<Vec<PathBuf>> {
    Ok(read("Folders")?.into_iter().map(PathBuf::from).collect())
}

pub(super) fn save_folders(folders: &[PathBuf]) -> Result<()> {
    let text: Option<Vec<String>> = folders.iter().map(|f| f.to_str().map(String::from)).collect();
    write("Folders", &text.context("a name outside Unicode")?)
}

/// The language chosen by the user, or for one start of the program by a variable; `None` follows the system.
pub fn language() -> Option<Lang> {
    let code = std::env::var("BROCCOLINO_LANG").unwrap_or_else(|_| one("Language"));
    Lang::from_code(&code)
}

/// Saves the choice and starts using it.
pub fn set_language(l: Option<Lang>) -> Result<()> {
    l.unwrap_or_else(Lang::from_system).make_own();
    write("Language", &l.map(|l| l.code().to_string()).into_iter().collect::<Vec<_>>())
}

/// Makes the program speak the chosen language. To be called at the start.
pub fn use_language() {
    if let Some(l) = language() {
        l.make_own();
    }
}

#[cfg(windows)]
mod sys {
    use super::super::registry::{self, REG_MULTI_SZ};
    use anyhow::Result;

    const KEY: &str = "Software\\Broccolino";

    pub fn read(name: &str) -> Result<Vec<String>> {
        registry::read(KEY, name)
    }

    pub fn write(name: &str, items: &[String]) -> Result<()> {
        registry::write(KEY, name, REG_MULTI_SZ, items)
    }
}

#[cfg(not(windows))]
mod sys {
    use super::*;
    use std::collections::BTreeMap;

    fn load() -> Result<BTreeMap<String, Vec<String>>> {
        let p = dir().join("settings.json");
        match std::fs::read(&p) {
            Ok(b) => serde_json::from_slice(&b).with_context(|| format!("the settings file {} is damaged", p.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(e).with_context(|| format!("cannot read {}", p.display())),
        }
    }

    pub fn read(name: &str) -> Result<Vec<String>> {
        Ok(load()?.remove(name).unwrap_or_default())
    }

    pub fn write(name: &str, items: &[String]) -> Result<()> {
        let mut all = load()?;
        if items.is_empty() {
            all.remove(name);
        } else {
            all.insert(name.into(), items.into());
        }
        std::fs::create_dir_all(dir())?;
        let part = dir().join(format!("settings.{}.tmp", std::process::id()));
        std::fs::write(&part, serde_json::to_vec_pretty(&all)?)?;
        Ok(std::fs::rename(part, dir().join("settings.json"))?)
    }
}

#[cfg(not(windows))]
pub(super) fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into())
}

/// Where the settings are.
#[cfg(target_os = "macos")]
pub(super) fn dir() -> PathBuf {
    home().join("Library/Application Support/Broccolino")
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(super) fn dir() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("broccolino")
}

/// One of the folders described by the freedesktop.org standard.
#[cfg(not(any(windows, target_os = "macos")))]
pub(super) fn xdg(var: &str, default: &str) -> PathBuf {
    std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home().join(default))
}
