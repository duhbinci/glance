//! "Start with Windows" through the per-user Run key.
//!
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` value `Glance Helper` holds
//! `"<exe>" --tray`. The first run turns it on once (a `configured` marker file in the data
//! folder records that), so a later "off" from the user is respected.

// The UI is the caller; until it lands these are only used by tests.
#![allow(dead_code)]
// The registry is a C API.
#![allow(unsafe_code)]

use std::path::Path;

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
    REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW,
};
use windows::core::PCWSTR;

/// The Run key under HKCU.
pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// The value name under the Run key.
pub const VALUE_NAME: &str = "Glance Helper";
/// Command line flag the tray build starts with.
pub const TRAY_FLAG: &str = "--tray";
const MARKER: &str = "configured";

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The command stored in the Run value for `exe`.
pub fn run_command(exe: &Path) -> String {
    format!("\"{}\" {TRAY_FLAG}", exe.display())
}

/// Owns an open registry key and closes it on drop.
struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the handle came from a successful RegOpenKeyExW/RegCreateKeyExW and is
        // closed once.
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn open(subkey: &str, access: windows::Win32::System::Registry::REG_SAM_FLAGS) -> Option<Key> {
    let subkey = wide(subkey);
    let mut key = HKEY::default();
    // SAFETY: `subkey` is NUL-terminated and outlives the call; `key` is a valid out-pointer.
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            None,
            access,
            &mut key,
        )
    };
    (status == ERROR_SUCCESS).then_some(Key(key))
}

fn read_value(subkey: &str, name: &str) -> Option<String> {
    let key = open(subkey, KEY_QUERY_VALUE)?;
    let name = wide(name);
    let mut kind = REG_VALUE_TYPE::default();
    let mut size = 0u32;
    // SAFETY: first call only asks for the type and byte size.
    let status = unsafe {
        RegQueryValueExW(
            key.0,
            PCWSTR(name.as_ptr()),
            None,
            Some(&mut kind),
            None,
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS || kind != REG_SZ {
        return None;
    }
    let mut buffer = vec![0u16; (size as usize).div_ceil(2) + 1];
    let mut capacity = u32::try_from(buffer.len() * 2).ok()?;
    // SAFETY: `buffer` has `capacity` writable bytes.
    let status = unsafe {
        RegQueryValueExW(
            key.0,
            PCWSTR(name.as_ptr()),
            None,
            Some(&mut kind),
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut capacity),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let units = (capacity as usize / 2).min(buffer.len());
    let text = String::from_utf16_lossy(&buffer[..units]);
    Some(text.trim_end_matches('\0').to_string())
}

fn write_value(subkey: &str, name: &str, data: &str) -> Result<(), String> {
    let subkey = wide(subkey);
    let mut key = HKEY::default();
    // SAFETY: `subkey` is NUL-terminated; `key` is a valid out-pointer.
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        )
    };
    if status != ERROR_SUCCESS {
        return Err("could not open the Windows startup registry key".to_string());
    }
    let key = Key(key);
    let name = wide(name);
    let data: Vec<u8> = wide(data).into_iter().flat_map(u16::to_le_bytes).collect();
    // SAFETY: `name` is NUL-terminated and `data` is the UTF-16 bytes with a terminator.
    let status = unsafe { RegSetValueExW(key.0, PCWSTR(name.as_ptr()), None, REG_SZ, Some(&data)) };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err("could not write the Windows startup entry".to_string())
    }
}

fn delete_value(subkey: &str, name: &str) -> Result<(), String> {
    let Some(key) = open(subkey, KEY_SET_VALUE) else {
        return Ok(());
    };
    let name = wide(name);
    // SAFETY: `name` is NUL-terminated.
    let status = unsafe { RegDeleteValueW(key.0, PCWSTR(name.as_ptr())) };
    if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err("could not remove the Windows startup entry".to_string())
    }
}

/// Whether the Run entry exists.
pub fn is_enabled() -> bool {
    read_value(RUN_KEY, VALUE_NAME).is_some()
}

/// Adds the Run entry for the running executable (replacing an older path).
pub fn enable() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|_| "could not find this program".to_string())?;
    write_value(RUN_KEY, VALUE_NAME, &run_command(&exe))
}

/// Removes the Run entry (not an error when it is already gone).
pub fn disable() -> Result<(), String> {
    delete_value(RUN_KEY, VALUE_NAME)
}

/// On the first run (no `configured` marker in `data_dir`) turns autostart on and writes the
/// marker; later runs do nothing. Returns true when it enabled autostart now.
pub fn enable_on_first_run(data_dir: &Path) -> Result<bool, String> {
    first_run_with(data_dir, enable)
}

fn first_run_with(
    data_dir: &Path,
    turn_on: impl FnOnce() -> Result<(), String>,
) -> Result<bool, String> {
    let marker = data_dir.join(MARKER);
    if marker.exists() {
        return Ok(false);
    }
    std::fs::create_dir_all(data_dir)
        .map_err(|_| "could not create the data folder".to_string())?;
    turn_on()?;
    std::fs::write(&marker, b"1")
        .map_err(|_| "could not write the first-run marker".to_string())?;
    Ok(true)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn command_quotes_the_path() {
        assert_eq!(
            run_command(Path::new(r"C:\Program Files\Glance\glance-helper.exe")),
            r#""C:\Program Files\Glance\glance-helper.exe" --tray"#
        );
        assert_eq!(run_command(Path::new("")), "\"\" --tray");
        assert_eq!(
            run_command(Path::new(r"C:\Glänce\x.exe")),
            "\"C:\\Glänce\\x.exe\" --tray"
        );
    }

    #[test]
    fn wide_text_is_utf16_with_a_terminator() {
        assert_eq!(wide(""), vec![0]);
        assert_eq!(wide("aé"), vec![0x61, 0xE9, 0]);
    }

    #[test]
    fn registry_round_trip_on_a_scratch_key() {
        let key = format!(r"Software\GlanceTest\Run{}", std::process::id());
        assert_eq!(read_value(&key, VALUE_NAME), None);
        write_value(&key, VALUE_NAME, r#""C:\a b\x.exe" --tray"#).unwrap();
        assert_eq!(
            read_value(&key, VALUE_NAME).as_deref(),
            Some(r#""C:\a b\x.exe" --tray"#)
        );
        write_value(&key, VALUE_NAME, "second").unwrap();
        assert_eq!(read_value(&key, VALUE_NAME).as_deref(), Some("second"));
        delete_value(&key, VALUE_NAME).unwrap();
        delete_value(&key, VALUE_NAME).unwrap();
        assert_eq!(read_value(&key, VALUE_NAME), None);
        // Clean up the scratch key itself.
        let parent = wide(r"Software\GlanceTest");
        // SAFETY: `parent` is NUL-terminated; the key holds only this test's subkey.
        unsafe {
            let _ = windows::Win32::System::Registry::RegDeleteTreeW(
                HKEY_CURRENT_USER,
                PCWSTR(parent.as_ptr()),
            );
        }
    }

    #[test]
    fn first_run_turns_on_once() {
        let dir = std::env::temp_dir().join(format!("glance-autostart-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut calls = 0;
        assert!(
            first_run_with(&dir, || {
                calls += 1;
                Ok(())
            })
            .unwrap()
        );
        assert!(!first_run_with(&dir, || Err("must not run".to_string())).unwrap());
        assert_eq!(calls, 1);
        // A failed enable leaves no marker, so it is tried again next time.
        let other = dir.join("again");
        assert!(first_run_with(&other, || Err("no".to_string())).is_err());
        assert!(!other.join(MARKER).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn first_run_reports_an_unusable_data_folder() {
        let dir = std::env::temp_dir().join(format!("glance-autostart-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // A file where a folder is needed makes create_dir_all fail.
        let blocker = dir.join("blocker");
        std::fs::write(&blocker, b"x").unwrap();
        let result = first_run_with(&blocker.join("sub"), || Ok(()));
        assert_eq!(result.err().unwrap(), "could not create the data folder");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
