//! Reading and writing values in the user's part of the Windows registry.
use super::*;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Registry::*;
pub(super) use windows_sys::Win32::System::Registry::{REG_MULTI_SZ, REG_SZ};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn check(code: WIN32_ERROR) -> Result<()> {
    match code {
        ERROR_SUCCESS => Ok(()),
        e => Err(std::io::Error::from_raw_os_error(e as i32)).context("the Windows registry"),
    }
}

/// A list of texts. An empty one removes the value.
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

pub(super) fn read(key: &str, name: &str) -> Result<Vec<String>> {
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

/// A single text; the value without a name is the default one of the key.
pub fn text(hive: HKEY, key: &str, name: &str) -> Option<String> {
    let mut b = [0u16; 1024];
    let mut n = size_of_val(&b) as u32;
    let r = unsafe { RegGetValueW(hive, wide(key).as_ptr(), wide(name).as_ptr(), RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ, null_mut(), b.as_mut_ptr().cast(), &mut n) };
    (r == 0).then(|| String::from_utf16_lossy(&b[..(n as usize / 2).saturating_sub(1)]))
}

/// The keys inside a key.
pub fn names(hive: HKEY, key: &str) -> Vec<String> {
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
    use super::*;

    #[test]
    fn registry_roundtrip() {
        let key = format!("Software\\BroccolinoTest{}", std::process::id());
        let v = vec!["C:\\My files".to_string(), "D:\\Żółć 🥦".into()];
        assert!(read(&key, "x").unwrap().is_empty());
        write(&key, "x", REG_MULTI_SZ, &v).unwrap();
        assert_eq!(read(&key, "x").unwrap(), v);
        write(&key, "x", REG_MULTI_SZ, &[]).unwrap();
        write(&key, "x", REG_MULTI_SZ, &[]).unwrap();
        assert!(read(&key, "x").unwrap().is_empty());
        unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, wide(&key).as_ptr()) };
    }
}
