//! Opening the panel in whichever browser this computer has.
use super::registry::{names, text, wide};
use super::*;
use std::process::Command;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::UI::Shell::*;

/// An ordinary tab in the default browser, or in the first one that works when its entry is broken.
pub fn open(url: &str) -> Result<()> {
    let exe = installed().into_iter().next().context("there is no browser on this computer")?;
    Command::new(exe).arg(url).spawn().map(drop).context("the browser did not start")
}

/// Browsers that really exist, the default one first. An uninstalled one may leave just an entry behind.
fn installed() -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = default().into_iter().collect();
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        const LIST: &str = "SOFTWARE\\Clients\\StartMenuInternet";
        all.extend(names(hive, LIST).iter().filter_map(|n| exe_of(&text(hive, &format!("{LIST}\\{n}\\shell\\open\\command"), "")?)));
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

/// Just the program from a command in the registry.
fn exe_of(command: &str) -> Option<PathBuf> {
    let c = command.trim();
    let exe = match c.strip_prefix('"') {
        Some(rest) => rest.split('"').next()?,
        None => c.find(".exe").map_or(c, |i| &c[..i + 4]),
    };
    (!exe.is_empty()).then(|| exe.into())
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
