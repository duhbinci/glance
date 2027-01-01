//! Persistent helper identity, certificate and paired phones.

#[cfg(unix)]
use std::fs::Permissions as FsPermissions;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use glance_protocol::{Ident, Permissions};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

/// Current helper state file format number.
pub const STATE_FORMAT: u32 = 1;
/// Maximum number of paired phones.
pub const MAX_PHONES: usize = 32;
/// Minimum time between last-seen writes.
pub const LAST_SEEN_INTERVAL_SECS: u64 = 3_600;

const STATE_FILE: &str = "helper.json";
/// Folder with the settings of each phone, one file per phone id.
const SETTINGS_DIR: &str = "phone-settings";
/// Most settings files kept; the oldest go first.
const MAX_SETTINGS_FILES: usize = 64;
const CERT_FILE: &str = "cert.der";
const KEY_FILE: &str = "key.der";

/// Error from reading or changing helper state files.
#[derive(Debug, Error)]
pub enum StateError {
    /// A filesystem operation failed.
    #[error("state file {path} failed: {source}")]
    Io {
        /// File or folder path.
        path: String,
        /// Underlying error.
        #[source]
        source: io::Error,
    },
    /// A state file is damaged.
    #[error("state file {path} is damaged")]
    Damaged {
        /// File path.
        path: String,
    },
    /// A state file uses a format this build does not know.
    #[error("state file {path} uses unsupported format {format}")]
    UnsupportedFormat {
        /// File path.
        path: String,
        /// Found format number.
        format: u32,
    },
    /// A certificate exists without its private key.
    #[error("certificate {cert} has no key at {key}")]
    MissingKey {
        /// Certificate path.
        cert: String,
        /// Missing key path.
        key: String,
    },
    /// A private key exists without its certificate.
    #[error("key {key} has no certificate at {cert}")]
    MissingCertificate {
        /// Expected certificate path.
        cert: String,
        /// Existing key path.
        key: String,
    },
    /// Generating the certificate failed.
    #[error("could not generate helper certificate")]
    Certificate,
    /// The system random source failed.
    #[error("system random source failed")]
    Random,
    /// All 32 phone places are full.
    #[error("all {MAX_PHONES} phone places are already paired")]
    TooManyPhones,
    /// A phone name is invalid.
    #[error("invalid phone name")]
    InvalidName,
    /// Internal state lock was poisoned.
    #[error("internal state lock failed")]
    Lock,
}

/// One paired phone as stored on disk.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredPhone {
    /// Short random phone id.
    pub id: Ident,
    /// Name chosen by the phone.
    pub name: String,
    /// Lowercase hex SHA-256 of the phone credential.
    pub credential_hash: String,
    /// Permissions granted when the phone paired.
    pub permissions: Permissions,
    /// May receive provisioned secrets (API keys, calendar URLs). Missing means false.
    #[serde(default)]
    pub provision: bool,
    /// Unix seconds when the phone paired.
    pub paired_at: u64,
    /// Unix seconds when the phone was last seen.
    pub last_seen: u64,
}

/// Helper identity and certificate loaded from the data folder.
#[derive(Debug)]
pub struct HelperIdentity {
    /// Random helper id.
    pub id: Ident,
    /// Certificate DER bytes.
    pub cert_der: Vec<u8>,
    /// PKCS#8 private key DER bytes.
    pub key_der: Vec<u8>,
    /// SHA-256 of the certificate DER bytes.
    pub fingerprint: [u8; 32],
}

/// Settings a phone keeps on this helper. They outlive the pairing, so that the phone gets them
/// back after the app was removed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsBackup {
    /// Phone id of the pairing that kept them.
    pub phone: Ident,
    /// Make and model of the phone.
    pub device: String,
    /// Unix seconds when they last changed.
    pub saved_at: u64,
    /// The settings as the phone sent them.
    pub settings: serde_json::Value,
}

#[derive(Debug, Serialize, Deserialize)]
struct StateFile {
    format: u32,
    id: Ident,
    phones: Vec<StoredPhone>,
}

/// Handles one data folder with locked read-modify-write state changes.
#[derive(Debug)]
pub struct Store {
    dir: PathBuf,
    lock: Mutex<()>,
}

impl Store {
    /// Opens or creates the data folder, state file and certificate.
    pub fn open(dir: impl AsRef<Path>) -> Result<(Store, HelperIdentity), StateError> {
        let dir = dir.as_ref().to_path_buf();
        ensure_dir(&dir)?;
        let store = Store {
            dir,
            lock: Mutex::new(()),
        };
        let identity = {
            let _guard = store.lock()?;
            store.ensure_files()?
        };
        Ok((store, identity))
    }

    /// Returns the data folder path.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn lock(&self) -> Result<MutexGuard<'_, ()>, StateError> {
        self.lock.lock().map_err(|_| StateError::Lock)
    }

    fn state_path(&self) -> PathBuf {
        self.dir.join(STATE_FILE)
    }

    fn ensure_files(&self) -> Result<HelperIdentity, StateError> {
        let state = match self.read_state_locked() {
            Ok(state) => state,
            Err(StateError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
                let id = new_helper_id()?;
                let state = StateFile {
                    format: STATE_FORMAT,
                    id,
                    phones: Vec::new(),
                };
                self.write_state_locked(&state)?;
                state
            }
            Err(error) => return Err(error),
        };
        let (cert_der, key_der) = self.load_or_create_certificate_locked()?;
        let digest = Sha256::digest(&cert_der);
        let mut fingerprint = [0u8; 32];
        fingerprint.copy_from_slice(&digest);
        Ok(HelperIdentity {
            id: state.id,
            cert_der,
            key_der,
            fingerprint,
        })
    }

    fn load_or_create_certificate_locked(&self) -> Result<(Vec<u8>, Vec<u8>), StateError> {
        let cert_path = self.dir.join(CERT_FILE);
        let key_path = self.dir.join(KEY_FILE);
        match (cert_path.exists(), key_path.exists()) {
            (true, false) => {
                return Err(StateError::MissingKey {
                    cert: cert_path.display().to_string(),
                    key: key_path.display().to_string(),
                });
            }
            (false, true) => {
                return Err(StateError::MissingCertificate {
                    cert: cert_path.display().to_string(),
                    key: key_path.display().to_string(),
                });
            }
            (true, true) => {
                let cert = read_file(&cert_path)?;
                let key = read_file(&key_path)?;
                if cert.is_empty() || key.is_empty() {
                    return Err(StateError::Damaged {
                        path: if cert.is_empty() {
                            cert_path.display().to_string()
                        } else {
                            key_path.display().to_string()
                        },
                    });
                }
                return Ok((cert, key));
            }
            (false, false) => {}
        }

        let generated = rcgen::generate_simple_self_signed(vec!["helper.example".to_string()])
            .map_err(|_| StateError::Certificate)?;
        let cert_der = generated.cert.der().to_vec();
        let key_der = generated.signing_key.serialize_der();
        write_atomic(&cert_path, &cert_der)?;
        write_atomic(&key_path, &key_der)?;
        Ok((cert_der, key_der))
    }

    fn read_state_locked(&self) -> Result<StateFile, StateError> {
        let path = self.state_path();
        let path_text = path.display().to_string();
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(source) => {
                return Err(StateError::Io {
                    path: path_text,
                    source,
                });
            }
        };
        let state: StateFile = serde_json::from_str(&text).map_err(|_| StateError::Damaged {
            path: path_text.clone(),
        })?;
        if state.format != STATE_FORMAT {
            return Err(StateError::UnsupportedFormat {
                path: path_text,
                format: state.format,
            });
        }
        if state.phones.len() > MAX_PHONES {
            return Err(StateError::Damaged { path: path_text });
        }
        for phone in &state.phones {
            if !is_valid_phone_name(&phone.name) || decode_hex_32(&phone.credential_hash).is_none()
            {
                return Err(StateError::Damaged { path: path_text });
            }
        }
        Ok(state)
    }

    fn write_state_locked(&self, state: &StateFile) -> Result<(), StateError> {
        let mut bytes = serde_json::to_vec_pretty(state).map_err(|_| StateError::Damaged {
            path: self.state_path().display().to_string(),
        })?;
        bytes.push(b'\n');
        write_atomic(&self.state_path(), &bytes)
    }

    /// Returns all paired phones.
    pub fn phones(&self) -> Result<Vec<StoredPhone>, StateError> {
        let _guard = self.lock()?;
        self.read_state_locked().map(|state| state.phones)
    }

    /// Finds a phone by the SHA-256 hash of its credential.
    pub fn find_by_hash(
        &self,
        credential_hash: &[u8; 32],
    ) -> Result<Option<StoredPhone>, StateError> {
        let hex = encode_hex_32(credential_hash);
        let _guard = self.lock()?;
        let state = self.read_state_locked()?;
        Ok(state
            .phones
            .into_iter()
            .find(|phone| phone.credential_hash == hex))
    }

    /// Saves a new phone before a pairing is sent, failing when full.
    pub fn add_phone(
        &self,
        name: &str,
        credential_hash: [u8; 32],
        permissions: Permissions,
        now: u64,
    ) -> Result<StoredPhone, StateError> {
        self.add_phone_with(name, credential_hash, permissions, false, now)
    }

    /// Saves a new phone with an explicit provision grant.
    pub fn add_phone_with(
        &self,
        name: &str,
        credential_hash: [u8; 32],
        permissions: Permissions,
        provision: bool,
        now: u64,
    ) -> Result<StoredPhone, StateError> {
        if !is_valid_phone_name(name) {
            return Err(StateError::InvalidName);
        }
        let _guard = self.lock()?;
        let mut state = self.read_state_locked()?;
        if state.phones.len() >= MAX_PHONES {
            return Err(StateError::TooManyPhones);
        }
        let id = new_phone_id(&state)?;
        let phone = StoredPhone {
            id,
            name: name.to_string(),
            credential_hash: encode_hex_32(&credential_hash),
            permissions,
            provision,
            paired_at: now,
            last_seen: now,
        };
        state.phones.push(phone.clone());
        self.write_state_locked(&state)?;
        Ok(phone)
    }

    /// Removes one phone from disk and returns it if it existed.
    pub fn revoke(&self, id: &Ident) -> Result<Option<StoredPhone>, StateError> {
        let _guard = self.lock()?;
        let mut state = self.read_state_locked()?;
        let Some(index) = state.phones.iter().position(|phone| &phone.id == id) else {
            return Ok(None);
        };
        let phone = state.phones.remove(index);
        self.write_state_locked(&state)?;
        Ok(Some(phone))
    }

    /// Keeps the settings of a phone. Unchanged ones are not written again.
    pub fn save_settings(&self, backup: &SettingsBackup) -> Result<(), StateError> {
        let _guard = self.lock()?;
        let dir = self.dir.join(SETTINGS_DIR);
        ensure_dir(&dir)?;
        let path = dir.join(format!("{}.json", backup.phone));
        let mut kept = self.settings_locked()?;
        if kept.iter().any(|old| {
            old.phone == backup.phone
                && old.device == backup.device
                && old.settings == backup.settings
        }) {
            return Ok(());
        }
        let mut bytes = serde_json::to_vec_pretty(backup).map_err(|_| StateError::Damaged {
            path: path.display().to_string(),
        })?;
        bytes.push(b'\n');
        write_atomic(&path, &bytes)?;
        kept.retain(|old| old.phone != backup.phone);
        kept.sort_by_key(|old| std::cmp::Reverse(old.saved_at));
        for old in kept.iter().skip(MAX_SETTINGS_FILES - 1) {
            let _ = fs::remove_file(dir.join(format!("{}.json", old.phone)));
        }
        Ok(())
    }

    /// The newest settings kept for this make and model. `in_use` tells which phone ids belong
    /// to another phone that is connected right now.
    pub fn find_settings(
        &self,
        device: &str,
        in_use: impl Fn(&Ident) -> bool,
    ) -> Result<Option<SettingsBackup>, StateError> {
        let _guard = self.lock()?;
        Ok(self
            .settings_locked()?
            .into_iter()
            .filter(|backup| backup.device == device && !in_use(&backup.phone))
            .max_by_key(|backup| backup.saved_at))
    }

    /// Every readable settings file; a damaged one must not hide the others.
    fn settings_locked(&self) -> Result<Vec<SettingsBackup>, StateError> {
        let dir = self.dir.join(SETTINGS_DIR);
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(source) => {
                return Err(StateError::Io {
                    path: dir.display().to_string(),
                    source,
                });
            }
        };
        Ok(entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "json")
            })
            .filter_map(|path| serde_json::from_slice(&fs::read(path).ok()?).ok())
            .collect())
    }

    /// Updates a phone's last-seen time at most once an hour.
    pub fn touch_last_seen(&self, id: &Ident, now: u64) -> Result<bool, StateError> {
        let _guard = self.lock()?;
        let mut state = self.read_state_locked()?;
        let Some(phone) = state.phones.iter_mut().find(|phone| &phone.id == id) else {
            return Ok(false);
        };
        if now < phone.last_seen || now - phone.last_seen < LAST_SEEN_INTERVAL_SECS {
            return Ok(false);
        }
        phone.last_seen = now;
        self.write_state_locked(&state)?;
        Ok(true)
    }
}

fn ensure_dir(dir: &Path) -> Result<(), StateError> {
    if !dir.exists() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .map_err(|source| StateError::Io {
                    path: dir.display().to_string(),
                    source,
                })?;
        }
        #[cfg(not(unix))]
        {
            DirBuilder::new()
                .recursive(true)
                .create(dir)
                .map_err(|source| StateError::Io {
                    path: dir.display().to_string(),
                    source,
                })?;
        }
    }
    let metadata = fs::metadata(dir).map_err(|source| StateError::Io {
        path: dir.display().to_string(),
        source,
    })?;
    if !metadata.is_dir() {
        return Err(StateError::Io {
            path: dir.display().to_string(),
            source: io::Error::new(io::ErrorKind::NotADirectory, "not a directory"),
        });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, FsPermissions::from_mode(0o700)).map_err(|source| {
            StateError::Io {
                path: dir.display().to_string(),
                source,
            }
        })?;
    }
    Ok(())
}

fn read_file(path: &Path) -> Result<Vec<u8>, StateError> {
    fs::read(path).map_err(|source| StateError::Io {
        path: path.display().to_string(),
        source,
    })
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), StateError> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut attempt = 0u8;
    let (temp_path, mut file) = loop {
        let mut random = [0u8; 8];
        getrandom::fill(&mut random).map_err(|_| StateError::Random)?;
        let name = format!(
            ".{}.tmp-{}",
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("glance"),
            encode_hex(&random)
        );
        let temp_path = dir.join(name);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&temp_path) {
            Ok(file) => break (temp_path, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && attempt < 8 => {
                attempt += 1;
            }
            Err(source) => {
                return Err(StateError::Io {
                    path: temp_path.display().to_string(),
                    source,
                });
            }
        }
    };

    let result = (|| -> io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp_path, path)
    })();
    if let Err(source) = result {
        let _ = fs::remove_file(&temp_path);
        return Err(StateError::Io {
            path: path.display().to_string(),
            source,
        });
    }
    Ok(())
}

fn new_helper_id() -> Result<Ident, StateError> {
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| StateError::Random)?;
    let text = format!("h{}", encode_hex(&random));
    Ident::parse(&text).map_err(|_| StateError::Random)
}

fn new_phone_id(state: &StateFile) -> Result<Ident, StateError> {
    for _ in 0..8 {
        let mut random = [0u8; 8];
        getrandom::fill(&mut random).map_err(|_| StateError::Random)?;
        let text = format!("p{}", encode_hex(&random));
        let id = Ident::parse(&text).map_err(|_| StateError::Random)?;
        if !state.phones.iter().any(|phone| phone.id == id) {
            return Ok(id);
        }
    }
    Err(StateError::Random)
}

fn encode_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

fn encode_hex_32(bytes: &[u8; 32]) -> String {
    encode_hex(bytes)
}

fn decode_hex_32(text: &str) -> Option<[u8; 32]> {
    let bytes = text.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for i in 0..32 {
        let hi = hex_digit(bytes[i * 2])?;
        let lo = hex_digit(bytes[i * 2 + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

fn is_valid_phone_name(name: &str) -> bool {
    if name.chars().any(char::is_control) {
        return false;
    }
    let count = name.trim().chars().count();
    (1..=64).contains(&count)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};
    use std::thread;

    fn temp_dir() -> PathBuf {
        let mut random = [0u8; 8];
        getrandom::fill(&mut random).unwrap();
        let name: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let dir =
            std::env::temp_dir().join(format!("glance-state-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn phone_hash(seed: u8) -> [u8; 32] {
        [seed; 32]
    }

    #[test]
    fn creates_files_with_modes_and_restarts_same_identity() {
        let dir = temp_dir();
        let (store, identity) = Store::open(&dir).unwrap();
        assert!(identity.id.as_str().starts_with('h'));
        assert_eq!(identity.fingerprint.len(), 32);
        let cert_path = dir.join("cert.der");
        let key_path = dir.join("key.der");
        let state_path = dir.join("helper.json");
        assert!(state_path.is_file());
        assert_eq!(fs::read(&cert_path).unwrap(), identity.cert_der);
        assert_eq!(fs::read(&key_path).unwrap(), identity.key_der);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
                0o700
            );
            for path in [&cert_path, &key_path, &state_path] {
                assert_eq!(
                    fs::metadata(path).unwrap().permissions().mode() & 0o777,
                    0o600
                );
            }
        }
        let phone = store
            .add_phone(
                "Test phone",
                phone_hash(1),
                Permissions {
                    view: true,
                    media: true,
                    actions: false,
                },
                1000,
            )
            .unwrap();
        assert_eq!(phone.paired_at, 1000);
        assert_eq!(phone.last_seen, 1000);
        assert!(store.find_by_hash(&phone_hash(1)).unwrap().is_some());
        assert!(store.find_by_hash(&phone_hash(2)).unwrap().is_none());
        drop(store);

        let (store2, identity2) = Store::open(&dir).unwrap();
        assert_eq!(identity2.id, identity.id);
        assert_eq!(identity2.cert_der, identity.cert_der);
        assert_eq!(identity2.key_der, identity.key_der);
        assert_eq!(store2.phones().unwrap().len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_helper_json_without_provision_still_loads() {
        let dir = temp_dir();
        let (store, identity) = Store::open(&dir).unwrap();
        drop(store);
        let hash = "01".repeat(32);
        let json = format!(
            r#"{{"format":1,"id":"{}","phones":[{{"id":"h0123456789abcdef","name":"Old phone","credentialHash":"{hash}","permissions":{{"view":true,"media":true,"actions":false}},"pairedAt":1000,"lastSeen":2000}}]}}"#,
            identity.id
        );
        fs::write(dir.join("helper.json"), json).unwrap();
        let (store, _) = Store::open(&dir).unwrap();
        let phones = store.phones().unwrap();
        assert_eq!(phones.len(), 1);
        assert!(!phones[0].provision);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn last_seen_written_at_most_once_an_hour() {
        let dir = temp_dir();
        let (store, _) = Store::open(&dir).unwrap();
        let phone = store
            .add_phone("Test phone", phone_hash(3), Permissions::default(), 1000)
            .unwrap();
        assert!(!store.touch_last_seen(&phone.id, 2000).unwrap());
        assert_eq!(store.phones().unwrap()[0].last_seen, 1000);
        assert!(store.touch_last_seen(&phone.id, 4600).unwrap());
        assert_eq!(store.phones().unwrap()[0].last_seen, 4600);
        assert!(!store.touch_last_seen(&phone.id, 7000).unwrap());
        assert!(!store.touch_last_seen(&phone.id, 100).unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn revoke_removes_phone_and_reports_missing() {
        let dir = temp_dir();
        let (store, _) = Store::open(&dir).unwrap();
        let phone = store
            .add_phone("Test phone", phone_hash(4), Permissions::default(), 1000)
            .unwrap();
        let removed = store.revoke(&phone.id).unwrap().unwrap();
        assert_eq!(removed.id, phone.id);
        assert!(store.revoke(&phone.id).unwrap().is_none());
        assert!(store.phones().unwrap().is_empty());
        let missing = Ident::parse("pmissing").unwrap();
        assert!(store.revoke(&missing).unwrap().is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn maximum_32_phones() {
        let dir = temp_dir();
        let (store, _) = Store::open(&dir).unwrap();
        for i in 0..32u8 {
            let hash = [i.wrapping_add(10); 32];
            assert!(
                store
                    .add_phone("Test phone", hash, Permissions::default(), u64::from(i))
                    .is_ok()
            );
        }
        let past = store.add_phone("Test phone", [99u8; 32], Permissions::default(), 100);
        assert!(matches!(past, Err(StateError::TooManyPhones)));
        assert_eq!(store.phones().unwrap().len(), 32);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn damaged_and_newer_format_files_stay_unchanged() {
        let dir = temp_dir();
        let (store, _) = Store::open(&dir).unwrap();
        drop(store);
        let state_path = dir.join("helper.json");
        let original = fs::read_to_string(&state_path).unwrap();
        let damaged = b"{ not json".to_vec();
        fs::write(&state_path, &damaged).unwrap();
        match Store::open(&dir) {
            Err(StateError::Damaged { path }) => assert!(path.ends_with("helper.json")),
            other => panic!("expected damaged, got {other:?}"),
        }
        assert_eq!(fs::read(&state_path).unwrap(), damaged);

        fs::write(
            &state_path,
            original.replace("\"format\": 1", "\"format\": 2"),
        )
        .unwrap();
        let newer = fs::read(&state_path).unwrap();
        match Store::open(&dir) {
            Err(StateError::UnsupportedFormat { format, path }) => {
                assert_eq!(format, 2);
                assert!(path.ends_with("helper.json"));
            }
            other => panic!("expected unsupported format, got {other:?}"),
        }
        assert_eq!(fs::read(&state_path).unwrap(), newer);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn certificate_without_key_is_named_error() {
        let dir = temp_dir();
        let (store, _) = Store::open(&dir).unwrap();
        drop(store);
        fs::remove_file(dir.join("key.der")).unwrap();
        match Store::open(&dir) {
            Err(StateError::MissingKey { cert, key }) => {
                assert!(cert.ends_with("cert.der"));
                assert!(key.ends_with("key.der"));
            }
            other => panic!("expected missing key, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn touch_and_revoke_race_keeps_phone_revoked() {
        let dir = temp_dir();
        let (store, _) = Store::open(&dir).unwrap();
        let store = Arc::new(store);
        for i in 0..12u8 {
            let phone = store
                .add_phone(
                    "Test phone",
                    [i.wrapping_add(50); 32],
                    Permissions::default(),
                    1000,
                )
                .unwrap();
            let barrier = Arc::new(Barrier::new(2));
            let s1 = Arc::clone(&store);
            let s2 = Arc::clone(&store);
            let id1 = phone.id.clone();
            let id2 = phone.id.clone();
            let b1 = Arc::clone(&barrier);
            let b2 = Arc::clone(&barrier);
            let t1 = thread::spawn(move || {
                b1.wait();
                let _ = s1.touch_last_seen(&id1, 10_000);
            });
            let t2 = thread::spawn(move || {
                b2.wait();
                let _ = s2.revoke(&id2);
            });
            t1.join().unwrap();
            t2.join().unwrap();
            assert!(
                !store.phones().unwrap().iter().any(|p| p.id == phone.id),
                "revoked phone came back after concurrent last_seen write"
            );
        }
        let _ = fs::remove_dir_all(&dir);
    }

    fn stored_phone() -> StoredPhone {
        StoredPhone {
            id: Ident::parse("p0123456789abcdef").unwrap(),
            name: "Phone".to_string(),
            credential_hash: "01".repeat(32),
            permissions: Permissions::default(),
            provision: false,
            paired_at: 1,
            last_seen: 1,
        }
    }

    #[test]
    fn key_without_certificate_is_named_error() {
        let dir = temp_dir();
        let (store, _) = Store::open(&dir).unwrap();
        drop(store);
        fs::remove_file(dir.join("cert.der")).unwrap();
        match Store::open(&dir) {
            Err(StateError::MissingCertificate { cert, key }) => {
                assert!(cert.ends_with("cert.der"));
                assert!(key.ends_with("key.der"));
            }
            other => panic!("expected missing certificate, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_certificate_or_key_file_is_damaged() {
        let dir = temp_dir();
        let (store, _) = Store::open(&dir).unwrap();
        drop(store);
        for file in ["cert.der", "key.der"] {
            let path = dir.join(file);
            let original = fs::read(&path).unwrap();
            fs::write(&path, b"").unwrap();
            match Store::open(&dir) {
                Err(StateError::Damaged { path }) => assert!(path.ends_with(file)),
                other => panic!("expected damaged for {file}, got {other:?}"),
            }
            fs::write(&path, original).unwrap();
        }
        assert!(Store::open(&dir).is_ok());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn damaged_phone_entries_are_rejected() {
        let dir = temp_dir();
        let (store, _) = Store::open(&dir).unwrap();
        let base = store.read_state_locked().unwrap();
        let good = stored_phone();
        let cases: Vec<Vec<StoredPhone>> = vec![
            vec![StoredPhone {
                name: "bad\nname".to_string(),
                ..good.clone()
            }],
            vec![StoredPhone {
                credential_hash: "not-a-hash".to_string(),
                ..good.clone()
            }],
            vec![good.clone(); MAX_PHONES + 1],
        ];
        for phones in cases {
            let state = StateFile {
                format: STATE_FORMAT,
                id: base.id.clone(),
                phones,
            };
            store.write_state_locked(&state).unwrap();
            assert!(matches!(Store::open(&dir), Err(StateError::Damaged { .. })));
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_phone_names_are_rejected_on_add() {
        let dir = temp_dir();
        let (store, _) = Store::open(&dir).unwrap();
        let long = "n".repeat(65);
        for name in ["", "   ", "bad\nname", long.as_str()] {
            assert!(matches!(
                store.add_phone(name, [1u8; 32], Permissions::default(), 1),
                Err(StateError::InvalidName)
            ));
        }
        assert!(store.phones().unwrap().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn provision_grant_is_saved_and_found_by_hash() {
        let dir = temp_dir();
        let (store, _) = Store::open(&dir).unwrap();
        let phone = store
            .add_phone_with(
                "Test phone",
                phone_hash(9),
                Permissions {
                    view: true,
                    media: false,
                    actions: true,
                },
                true,
                42,
            )
            .unwrap();
        let found = store.find_by_hash(&phone_hash(9)).unwrap().unwrap();
        assert_eq!(found.id, phone.id);
        assert!(found.provision);
        assert!(found.permissions.actions);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn data_folder_that_is_a_file_is_an_io_error() {
        let dir = temp_dir();
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("plain-file");
        fs::write(&path, b"x").unwrap();
        assert!(matches!(Store::open(&path), Err(StateError::Io { .. })));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hex_and_name_helpers() {
        assert_eq!(encode_hex(&[0x00, 0xab, 0xff]), "00abff");
        let round_trip = decode_hex_32(&encode_hex_32(&phone_hash(7))).unwrap();
        assert_eq!(round_trip, phone_hash(7));
        assert!(decode_hex_32("short").is_none());
        assert!(decode_hex_32(&"zz".repeat(32)).is_none());
        assert!(decode_hex_32(&"AB".repeat(32)).is_none());
        assert_eq!(hex_digit(b'f'), Some(15));
        assert_eq!(hex_digit(b'F'), None);

        assert!(is_valid_phone_name("Phone"));
        assert!(is_valid_phone_name(&"n".repeat(64)));
        assert!(!is_valid_phone_name(""));
        assert!(!is_valid_phone_name("   "));
        assert!(!is_valid_phone_name(&"n".repeat(65)));
        assert!(!is_valid_phone_name("bad\tname"));
    }

    #[test]
    fn settings_outlive_the_pairing_and_are_found_by_model() {
        let dir = temp_dir();
        let (store, _) = Store::open(&dir).unwrap();
        let backup = |phone: &str, device: &str, saved_at, theme: &str| SettingsBackup {
            phone: Ident::parse(phone).unwrap(),
            device: device.to_string(),
            saved_at,
            settings: serde_json::json!({"theme": theme}),
        };
        assert_eq!(store.find_settings("A", |_| false).unwrap(), None);
        let phone = store
            .add_phone("Glance", phone_hash(1), Permissions::default(), 1)
            .unwrap();
        let old = backup(phone.id.as_str(), "A", 10, "day");
        store.save_settings(&old).unwrap();
        store.save_settings(&backup("p2", "A", 20, "dusk")).unwrap();
        store
            .save_settings(&backup("p3", "B", 30, "night"))
            .unwrap();
        store.revoke(&phone.id).unwrap();

        // The same settings again keep their date.
        store
            .save_settings(&backup(phone.id.as_str(), "A", 99, "day"))
            .unwrap();
        let newest = store.find_settings("A", |_| false).unwrap().unwrap();
        assert_eq!(newest.phone.as_str(), "p2");
        // A second phone of the same model that is connected keeps its settings to itself.
        let free = store.find_settings("A", |id| id.as_str() == "p2").unwrap();
        assert_eq!(free, Some(old));

        fs::write(dir.join(SETTINGS_DIR).join("p2.json"), b"{broken").unwrap();
        assert!(store.find_settings("A", |_| false).unwrap().is_some());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn only_the_newest_settings_files_are_kept() {
        let dir = temp_dir();
        let (store, _) = Store::open(&dir).unwrap();
        for index in 0..MAX_SETTINGS_FILES as u64 + 2 {
            store
                .save_settings(&SettingsBackup {
                    phone: Ident::parse(&format!("p{index}")).unwrap(),
                    device: format!("D{index}"),
                    saved_at: index,
                    settings: serde_json::json!({}),
                })
                .unwrap();
        }
        assert_eq!(store.settings_locked().unwrap().len(), MAX_SETTINGS_FILES);
        assert_eq!(store.find_settings("D0", |_| false).unwrap(), None);
        assert!(store.find_settings("D2", |_| false).unwrap().is_some());
        let _ = fs::remove_dir_all(dir);
    }
}
