//! Otwieranie panelu w przeglądarce, jaka jest na tym komputerze.
use super::autostart::wide;
use super::*;
use std::process::Command;
use std::ptr::{null, null_mut};
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::UI::Shell::*;

/// Te potrafią pokazać stronę w osobnym oknie, bez kart i paska adresu.
const APPS: [&str; 5] = ["msedge", "chrome", "brave", "vivaldi", "chromium"];

/// Osobne okno z panelem. `None`, gdy żadna przeglądarka tego nie potrafi.
pub fn app_window(url: &str, size: &str) -> Option<Result<()>> {
    let exe = installed().into_iter().find(|p| p.file_stem().is_some_and(|n| APPS.iter().any(|a| n.eq_ignore_ascii_case(a))))?;
    let data = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Broccolino").join("okna");
    let mut c = Command::new(exe);
    c.arg(format!("--app={url}")).arg(format!("--user-data-dir={}", data.display())).arg(format!("--window-size={size}"));
    Some(c.args(["--no-first-run", "--no-default-browser-check", "--disable-sync"]).spawn().map(drop).context("przeglądarka się nie uruchomiła"))
}

/// Zwykła karta w domyślnej przeglądarce, a gdy jej wpis jest zepsuty, w pierwszej działającej.
pub fn open(url: &str) -> Result<()> {
    let exe = installed().into_iter().next().context("na tym komputerze nie ma przeglądarki")?;
    Command::new(exe).arg(url).spawn().map(drop).context("przeglądarka się nie uruchomiła")
}

/// Przeglądarki, które naprawdę istnieją; domyślna jako pierwsza. Po odinstalowanej potrafi zostać sam wpis.
fn installed() -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = default().into_iter().collect();
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        const LIST: &str = "SOFTWARE\\Clients\\StartMenuInternet";
        all.extend(names(hive, LIST).iter().filter_map(|n| exe_of(&text(hive, &format!("{LIST}\\{n}\\shell\\open\\command"))?)));
    }
    let mut seen = Vec::new();
    all.retain(|p| {
        let name = p.to_string_lossy().to_lowercase();
        let good = p.is_file() && !name.ends_with("iexplore.exe") && !seen.contains(&name);
        seen.push(name);
        good
    });
    all
}

fn default() -> Option<PathBuf> {
    let mut b = [0u16; 1024];
    let mut n = b.len() as u32;
    let r = unsafe { AssocQueryStringW(ASSOCF_IS_PROTOCOL, ASSOCSTR_EXECUTABLE, wide("http").as_ptr(), wide("open").as_ptr(), b.as_mut_ptr(), &mut n) };
    (r == 0 && n > 1).then(|| String::from_utf16_lossy(&b[..n as usize - 1]).into())
}

/// Sam program z polecenia w rejestrze.
fn exe_of(command: &str) -> Option<PathBuf> {
    let c = command.trim();
    let exe = match c.strip_prefix('"') {
        Some(rest) => rest.split('"').next()?,
        None => c.find(".exe").map_or(c, |i| &c[..i + 4]),
    };
    (!exe.is_empty()).then(|| exe.into())
}

fn text(hive: HKEY, key: &str) -> Option<String> {
    let mut b = [0u16; 1024];
    let mut n = size_of_val(&b) as u32;
    let r = unsafe { RegGetValueW(hive, wide(key).as_ptr(), null(), RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ, null_mut(), b.as_mut_ptr().cast(), &mut n) };
    (r == 0).then(|| String::from_utf16_lossy(&b[..(n as usize / 2).saturating_sub(1)]))
}

fn names(hive: HKEY, key: &str) -> Vec<String> {
    let (mut k, mut out) = (null_mut(), Vec::new());
    unsafe {
        if RegOpenKeyExW(hive, wide(key).as_ptr(), 0, KEY_READ, &mut k) != 0 {
            return out;
        }
        loop {
            let mut b = [0u16; 256];
            let mut n = b.len() as u32;
            if RegEnumKeyExW(k, out.len() as u32, b.as_mut_ptr(), &mut n, null(), null_mut(), null_mut(), null_mut()) != 0 {
                break;
            }
            out.push(String::from_utf16_lossy(&b[..n as usize]));
        }
        RegCloseKey(k);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn program_is_cut_out_of_a_command() {
        let exe = |s: &str| super::exe_of(s).map(|p| p.display().to_string());
        assert_eq!(exe("\"C:\\A b\\x.exe\" -- \"%1\"").as_deref(), Some("C:\\A b\\x.exe"));
        assert_eq!(exe("C:\\A b\\x.exe -url").as_deref(), Some("C:\\A b\\x.exe"));
        assert_eq!(exe(" "), None);
    }
}
