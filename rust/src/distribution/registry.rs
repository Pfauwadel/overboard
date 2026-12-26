//! The little Overboard needs of the current user's registry. It only holds text here.

use std::io;
use std::ptr::null;

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows_sys::Win32::System::Registry::*;

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn check(code: WIN32_ERROR) -> io::Result<()> {
    if code == ERROR_SUCCESS { Ok(()) } else { Err(io::Error::from_raw_os_error(code as i32)) }
}

fn check_absent(code: WIN32_ERROR) -> io::Result<()> {
    if code == ERROR_FILE_NOT_FOUND { Ok(()) } else { check(code) }
}

/// A value of a key; `name` is empty for the key's default value.
pub fn read(key: &str, name: &str) -> Option<String> {
    let (key, name) = (wide(key), wide(name));
    let mut size = 0;
    let get = |data: *mut u16, size: &mut u32| unsafe {
        let none = std::ptr::null_mut();
        RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, none, data.cast(), size)
    };
    check(get(std::ptr::null_mut(), &mut size)).ok()?;
    let mut data = vec![0u16; size as usize / 2 + 1];
    size = data.len() as u32 * 2;
    check(get(data.as_mut_ptr(), &mut size)).ok()?;
    let length = data.iter().position(|c| *c == 0)?;
    String::from_utf16(&data[..length]).ok()
}

pub fn write(key: &str, name: &str, value: &str) -> io::Result<()> {
    let (key, name, value) = (wide(key), wide(name), wide(value));
    let bytes = value.len() as u32 * 2;
    check(unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), REG_SZ, value.as_ptr().cast(), bytes) })
}

pub fn delete_value(key: &str, name: &str) -> io::Result<()> {
    let (key, name) = (wide(key), wide(name));
    check_absent(unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) })
}

/// Deletes a key and everything in it.
pub fn delete_key(key: &str) -> io::Result<()> {
    let key = wide(key);
    unsafe {
        check_absent(RegDeleteTreeW(HKEY_CURRENT_USER, key.as_ptr()))?;
        check_absent(RegDeleteKeyExW(HKEY_CURRENT_USER, key.as_ptr(), 0, 0))
    }
}

/// Lets Explorer pick up new icons and commands without a restart.
pub fn associations_changed() {
    use windows_sys::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, null(), null()) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_is_read_back_then_deleted() {
        let key = format!(r"Software\Overboard-test-{}", std::process::id());
        let child = format!(r"{key}\shell\open");
        assert_eq!(read(&key, ""), None);
        write(&child, "", "\"C:\\été.exe\" \"%1\"").unwrap();
        write(&key, "Nom", "").unwrap();
        assert_eq!(read(&child, "").as_deref(), Some("\"C:\\été.exe\" \"%1\""));
        assert_eq!(read(&key, "Nom").as_deref(), Some(""));
        delete_value(&key, "Nom").unwrap();
        delete_value(&key, "Nom").unwrap();
        assert_eq!(read(&key, "Nom"), None);
        delete_key(&key).unwrap();
        delete_key(&key).unwrap();
        assert_eq!(read(&child, ""), None);
    }
}
