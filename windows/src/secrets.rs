//! Named secrets saved under the data folder, encrypted with Windows DPAPI.
//!
//! Each secret is one file, `<data dir>\secrets\<name>.dpapi`, holding the output of
//! `CryptProtectData` for the current Windows user. Another user (or another machine) cannot
//! decrypt it. Values are never logged, and plaintext buffers are zeroized.

// The UI is the caller; until it lands these are only used by tests.
#![allow(dead_code)]
// DPAPI is a C API.
#![allow(unsafe_code)]

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::core::w;
use zeroize::{Zeroize, Zeroizing};

/// Extra bytes mixed into the key so other DPAPI users on the account cannot read these files
/// by accident. It is not a secret.
const ENTROPY: &[u8] = b"glance-helper-secret-v1";
const EXTENSION: &str = "dpapi";
const MAX_NAME: usize = 64;
const MAX_SECRET_BYTES: usize = 64 * 1024;

fn blob(bytes: &[u8]) -> Result<CRYPT_INTEGER_BLOB, String> {
    Ok(CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(bytes.len()).map_err(|_| "secret is too large".to_string())?,
        pbData: bytes.as_ptr().cast_mut(),
    })
}

/// Copies a DPAPI output blob, wipes it and frees it.
fn take_output(out: CRYPT_INTEGER_BLOB) -> Zeroizing<Vec<u8>> {
    if out.pbData.is_null() {
        return Zeroizing::new(Vec::new());
    }
    // SAFETY: DPAPI allocated `cbData` bytes at `pbData` with LocalAlloc; we copy them, zero
    // them in place and release the allocation exactly once.
    unsafe {
        let slice = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let copy = Zeroizing::new(slice.to_vec());
        slice.zeroize();
        let _ = LocalFree(Some(HLOCAL(out.pbData.cast())));
        copy
    }
}

/// Encrypts `plain` for the current Windows user.
pub fn protect(plain: &[u8]) -> Result<Vec<u8>, String> {
    let input = blob(plain)?;
    let entropy = blob(ENTROPY)?;
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `input` and `entropy` point at live slices for the whole call; `output` is a
    // valid out-parameter that DPAPI fills.
    let result = unsafe {
        CryptProtectData(
            &input,
            w!("Glance Helper"),
            Some(&entropy),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    result.map_err(|_| "could not encrypt the secret".to_string())?;
    // The output is ciphertext; the wipe in `take_output` is just cheap hygiene.
    Ok(take_output(output).to_vec())
}

/// Decrypts data made by [`protect`] for the same Windows user.
pub fn unprotect(cipher: &[u8]) -> Result<Zeroizing<Vec<u8>>, String> {
    let input = blob(cipher)?;
    let entropy = blob(ENTROPY)?;
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: as in `protect`; no description out-pointer is requested.
    let result = unsafe {
        CryptUnprotectData(
            &input,
            None,
            Some(&entropy),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    result.map_err(|_| "could not decrypt the secret (wrong Windows user?)".to_string())?;
    Ok(take_output(output))
}

/// Folder holding the encrypted secrets.
pub fn secrets_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("secrets")
}

/// Secret names are 1 to 64 of letters, digits, `.`, `_` and `-` (so they are safe file names).
pub fn valid_secret_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && !name.starts_with('.')
}

fn secret_path(data_dir: &Path, name: &str) -> Result<PathBuf, String> {
    if !valid_secret_name(name) {
        return Err("secret names use letters, digits, . _ - (1 to 64 characters)".to_string());
    }
    Ok(secrets_dir(data_dir).join(format!("{name}.{EXTENSION}")))
}

/// Saves (or replaces) the named secret.
pub fn save_secret(data_dir: &Path, name: &str, value: &str) -> Result<(), String> {
    let path = secret_path(data_dir, name)?;
    if value.len() > MAX_SECRET_BYTES {
        return Err("secret is too large".to_string());
    }
    let cipher = protect(value.as_bytes())?;
    std::fs::create_dir_all(secrets_dir(data_dir))
        .map_err(|_| "could not create the secrets folder".to_string())?;
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, &cipher)
        .and_then(|()| std::fs::rename(&temp, &path))
        .map_err(|_| {
            let _ = std::fs::remove_file(&temp);
            "could not write the secret".to_string()
        })
}

/// Loads the named secret; `None` when it was never saved.
pub fn load_secret(data_dir: &Path, name: &str) -> Result<Option<Zeroizing<String>>, String> {
    let path = secret_path(data_dir, name)?;
    let cipher = match std::fs::read(&path) {
        Ok(cipher) => cipher,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("could not read the secret".to_string()),
    };
    let plain = unprotect(&cipher)?;
    let text = String::from_utf8(plain.to_vec()).map_err(|_| "secret is not text".to_string())?;
    Ok(Some(Zeroizing::new(text)))
}

/// Deletes the named secret; returns whether it existed.
pub fn delete_secret(data_dir: &Path, name: &str) -> Result<bool, String> {
    let path = secret_path(data_dir, name)?;
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err("could not delete the secret".to_string()),
    }
}

/// Names of the saved secrets, sorted.
pub fn list_secrets(data_dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(secrets_dir(data_dir)) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension()?.to_str()? != EXTENSION {
                return None;
            }
            let name = path.file_stem()?.to_str()?.to_string();
            valid_secret_name(&name).then_some(name)
        })
        .collect();
    names.sort();
    names
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("glance-secrets-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn dpapi_round_trip() {
        let cipher = protect(b"hunter2 \xc3\xa9").unwrap();
        assert!(!cipher.windows(7).any(|w| w == b"hunter2"));
        assert_eq!(&**unprotect(&cipher).unwrap(), b"hunter2 \xc3\xa9");
        assert!(unprotect(b"not a dpapi blob").is_err());
        assert_eq!(&**unprotect(&protect(b"").unwrap()).unwrap(), b"");
    }

    #[test]
    fn named_secrets_save_load_delete() {
        let dir = temp_dir("named");
        assert_eq!(load_secret(&dir, "github.token").unwrap(), None);
        save_secret(&dir, "github.token", "ghp_abc").unwrap();
        save_secret(&dir, "claude-key", "sk-1").unwrap();
        assert_eq!(
            load_secret(&dir, "github.token").unwrap().unwrap().as_str(),
            "ghp_abc"
        );
        // The file on disk does not hold the plain text.
        let raw = std::fs::read(secrets_dir(&dir).join("github.token.dpapi")).unwrap();
        assert!(!raw.windows(7).any(|w| w == b"ghp_abc"));
        save_secret(&dir, "github.token", "ghp_new").unwrap();
        assert_eq!(
            load_secret(&dir, "github.token").unwrap().unwrap().as_str(),
            "ghp_new"
        );
        assert_eq!(list_secrets(&dir), vec!["claude-key", "github.token"]);
        assert!(delete_secret(&dir, "github.token").unwrap());
        assert!(!delete_secret(&dir, "github.token").unwrap());
        assert_eq!(load_secret(&dir, "github.token").unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bad_names_rejected() {
        let dir = temp_dir("names");
        for name in ["", "..", "a/b", "a\\b", ".hidden", "x y", &"a".repeat(65)] {
            assert!(save_secret(&dir, name, "v").is_err(), "{name}");
            assert!(load_secret(&dir, name).is_err(), "{name}");
            assert!(delete_secret(&dir, name).is_err(), "{name}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn good_names_accepted() {
        for name in ["a", "github.token", "A_b-9", &"a".repeat(64)] {
            assert!(valid_secret_name(name), "{name}");
        }
        // Non-ASCII and spaces are not file-name safe here.
        for name in ["é", "a b", "a\nb"] {
            assert!(!valid_secret_name(name), "{name}");
        }
        // A leading dash is fine; a leading dot is not.
        assert!(valid_secret_name("-start"));
        assert!(!valid_secret_name(".start"));
    }

    #[test]
    fn oversized_secrets_are_refused() {
        let dir = temp_dir("large");
        let too_big = "a".repeat(MAX_SECRET_BYTES + 1);
        assert_eq!(
            save_secret(&dir, "big", &too_big).unwrap_err(),
            "secret is too large"
        );
        // A value at the limit still round-trips.
        save_secret(&dir, "edge", &"b".repeat(MAX_SECRET_BYTES)).unwrap();
        assert_eq!(
            load_secret(&dir, "edge").unwrap().unwrap().len(),
            MAX_SECRET_BYTES
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_or_non_text_secrets_fail_cleanly() {
        let dir = temp_dir("corrupt");
        std::fs::create_dir_all(secrets_dir(&dir)).unwrap();
        std::fs::write(secrets_dir(&dir).join("bad.dpapi"), b"garbage").unwrap();
        assert!(load_secret(&dir, "bad").is_err());
        // A valid DPAPI blob that does not hold UTF-8.
        let binary = protect(&[0xff, 0xfe, 0x00]).unwrap();
        std::fs::write(secrets_dir(&dir).join("bin.dpapi"), binary).unwrap();
        assert_eq!(load_secret(&dir, "bin").unwrap_err(), "secret is not text");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn listing_skips_foreign_files() {
        let dir = temp_dir("list");
        assert!(list_secrets(&dir).is_empty());
        std::fs::create_dir_all(secrets_dir(&dir)).unwrap();
        for file in ["kept.dpapi", "notes.txt", ".hidden.dpapi", "noext"] {
            std::fs::write(secrets_dir(&dir).join(file), b"x").unwrap();
        }
        assert_eq!(list_secrets(&dir), vec!["kept"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_reports_a_blocked_folder() {
        let dir = temp_dir("blocked");
        // A file where the secrets folder belongs.
        std::fs::write(dir.join("secrets"), b"x").unwrap();
        assert_eq!(
            save_secret(&dir, "a", "v").unwrap_err(),
            "could not create the secrets folder"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
