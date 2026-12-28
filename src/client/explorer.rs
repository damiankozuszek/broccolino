//! The "Broccolino" entry in Explorer's right-click menu, only for files from connected folders.
use super::registry::{wide, write};
use crate::i18n::tr;
use super::*;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Com::*;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::UI::Shell::*;

const CLASSES: &str = "Software\\Classes";
const KINDS: [&str; 2] = ["*", "Directory"];

/// Installs the menu for the given folders, and removes it when the list is empty.
pub fn register(folders: &[PathBuf], tray: &Path) -> Result<()> {
    register_in(CLASSES, folders, tray)
}

fn register_in(base: &str, folders: &[PathBuf], tray: &Path) -> Result<()> {
    if folders.is_empty() {
        for kind in KINDS {
            let key = wide(&format!("{base}\\{kind}\\shell\\Broccolino"));
            match unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, key.as_ptr()) } {
                ERROR_SUCCESS | ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => {}
                e => return Err(std::io::Error::from_raw_os_error(e as i32)).context("the Windows registry"),
            }
        }
        return Ok(());
    }
    let (only, exe) = (condition(folders), tray.display());
    for kind in KINDS {
        let key = format!("{base}\\{kind}\\shell\\Broccolino");
        let set = |sub: &str, name: &str, value: &str| write(&format!("{key}{sub}"), name, REG_SZ, &[value.to_string()]);
        set("", "MUIVerb", "Broccolino")?;
        set("", "Icon", &format!("\"{exe}\",0"))?;
        set("", "SubCommands", "")?;
        set("", "AppliesTo", &only)?;
        let mut items = vec![("1", "Share", "share", "Document")];
        if kind == "*" {
            items.push(("2", "Previous versions", "versions", "Single"));
        }
        for (n, label, what, many) in items {
            set(&format!("\\shell\\{n}"), "MUIVerb", &tr(label))?;
            set(&format!("\\shell\\{n}"), "MultiSelectModel", many)?;
            set(&format!("\\shell\\{n}\\command"), "", &format!("\"{exe}\" --window {what} \"%1\""))?;
        }
    }
    Ok(())
}

/// Explorer compares the path in its human-readable form: in a Polish Windows that may be `C:\Użytkownicy\…`, but
/// the plain one for files on a virtual drive, so we give both.
fn condition(folders: &[PathBuf]) -> String {
    let mut all = Vec::new();
    for f in folders {
        for p in [f.display().to_string(), shown_path(f)] {
            let one = format!("System.ItemPathDisplay:~<\"{}\\\"", p.trim_end_matches('\\'));
            if !all.contains(&one) {
                all.push(one);
            }
        }
    }
    all.join(" OR ")
}

/// The path with the folder names Explorer shows.
fn shown_path(p: &Path) -> String {
    let com = unsafe { CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED as u32) } >= 0;
    let mut out = PathBuf::new();
    let dirs: Vec<&Path> = p.ancestors().collect();
    for d in dirs.into_iter().rev() {
        match d.file_name() {
            Some(n) => out.push(shown_name(d).unwrap_or_else(|| n.to_string_lossy().into())),
            None => out.push(d),
        }
    }
    if com {
        unsafe { CoUninitialize() };
    }
    out.display().to_string()
}

fn shown_name(p: &Path) -> Option<String> {
    let (mut id, mut name, mut out) = (null_mut(), null_mut(), None);
    unsafe {
        if SHParseDisplayName(wide(&p.to_string_lossy()).as_ptr(), null_mut(), &mut id, 0, null_mut()) >= 0 {
            if SHGetNameFromIDList(id, SIGDN_PARENTRELATIVEEDITING, &mut name) >= 0 {
                let n = (0..).take_while(|i| *name.add(*i) != 0).count();
                out = Some(String::from_utf16_lossy(std::slice::from_raw_parts(name, n)));
                CoTaskMemFree(name.cast());
            }
            CoTaskMemFree(id.cast());
        }
    }
    out.filter(|s| !s.is_empty() && !s.contains(['\\', '"']))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::registry::read_text;

    #[test]
    fn menu_is_written_and_removed() {
        let base = format!("Software\\BroccolinoMenu{}", std::process::id());
        let dir = tempfile::tempdir().unwrap();
        register_in(&base, &[dir.path().into(), "D:\\My files".into()], Path::new("C:\\P\\broc-tray.exe")).unwrap();
        let get = |k: &str, n: &str| read_text(&format!("{base}\\{k}"), n).unwrap();
        let only = get("*\\shell\\Broccolino", "AppliesTo").unwrap();
        assert!(only.contains(&format!("~<\"{}\\\"", dir.path().display())) && only.ends_with(" OR System.ItemPathDisplay:~<\"D:\\My files\\\""), "{only}");
        assert_eq!(get("*\\shell\\Broccolino\\shell\\2\\command", "").unwrap(), "\"C:\\P\\broc-tray.exe\" --window versions \"%1\"");
        assert_eq!(get("Directory\\shell\\Broccolino\\shell\\2", "MUIVerb"), None);
        register_in(&base, &[], Path::new("x")).unwrap();
        register_in(&base, &[], Path::new("x")).unwrap();
        assert_eq!(get("*\\shell\\Broccolino", "MUIVerb"), None);
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(&base).as_ptr()) };
    }
}
