//! Persistent paired-helper metadata and credentials.
//!
//! Metadata (id, name, addresses, fingerprint, permissions) is plain JSON.
//! Credentials are kept separately through [`crate::secret_store::SecretStore`]
//! so they never land in the metadata file or logs.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use glance_protocol::{Ident, Permissions, Secret};
use serde::{Deserialize, Serialize};

use crate::secret_store::SecretStore;

const METADATA_FILE: &str = "helpers.json";

/// Error loading or saving paired helpers.
#[derive(Debug)]
pub enum StoreError {
    /// Metadata file I/O failed.
    Io(std::io::Error),
    /// Metadata or credential JSON was malformed.
    Format(&'static str),
    /// Secret storage failed.
    Secret(crate::secret_store::SecretStoreError),
}

impl fmt::Display for StoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "helper store I/O failed: {error}"),
            Self::Format(message) => write!(formatter, "helper store is damaged: {message}"),
            Self::Secret(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<std::io::Error> for StoreError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<crate::secret_store::SecretStoreError> for StoreError {
    fn from(error: crate::secret_store::SecretStoreError) -> Self {
        Self::Secret(error)
    }
}

/// One paired helper, including its per-phone credential.
#[derive(Clone)]
pub struct StoredHelper {
    /// Helper id.
    pub id: Ident,
    /// Display name chosen by the helper owner.
    pub name: String,
    /// Helper build version, last seen while connected.
    pub version: String,
    /// SHA-256 of the pinned helper certificate.
    pub fingerprint: [u8; 32],
    /// Addresses to try, newest first.
    pub addresses: Vec<String>,
    /// Permissions granted when paired or last connected.
    pub permissions: Permissions,
    /// Per-phone credential.
    pub credential: Secret,
    /// The user has answered whether to take the settings this helper kept, so it may keep the
    /// current ones. False after every pairing.
    pub settings_synced: bool,
}

impl fmt::Debug for StoredHelper {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StoredHelper")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("version", &self.version)
            .field("addresses", &self.addresses)
            .field("permissions", &self.permissions)
            .field("credential", &self.credential)
            .finish_non_exhaustive()
    }
}

/// Loaded helper list and the selected server id.
#[derive(Clone, Debug, Default)]
pub struct LoadedHelpers {
    /// Helpers that have both metadata and a credential.
    pub helpers: Vec<StoredHelper>,
    /// Ids with metadata but no credential (for example after Keystore reset).
    pub missing_credentials: Vec<String>,
    /// Selected server id, if it still exists.
    pub selected: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MetadataFile {
    format: u32,
    selected: Option<String>,
    helpers: Vec<HelperMetadata>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HelperMetadata {
    id: String,
    name: String,
    version: String,
    fingerprint: String,
    addresses: Vec<String>,
    permissions: Permissions,
    #[serde(default)]
    settings_synced: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct CredentialsFile {
    credentials: BTreeMap<String, Secret>,
}

/// Reads and writes metadata plus credentials for paired helpers.
pub struct PairingStore {
    dir: PathBuf,
    secrets: Box<dyn SecretStore>,
}

impl PairingStore {
    /// Creates a store in one data folder using the given secret backend.
    pub fn new(dir: impl Into<PathBuf>, secrets: Box<dyn SecretStore>) -> Self {
        Self {
            dir: dir.into(),
            secrets,
        }
    }

    /// Returns the data folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn metadata_path(&self) -> PathBuf {
        self.dir.join(METADATA_FILE)
    }

    /// Loads all paired helpers. Missing metadata yields an empty list.
    pub fn load(&self) -> Result<LoadedHelpers, StoreError> {
        let metadata = match std::fs::read_to_string(self.metadata_path()) {
            Ok(text) => {
                let file: MetadataFile =
                    serde_json::from_str(&text).map_err(|_| StoreError::Format("metadata JSON"))?;
                if file.format != 1 {
                    return Err(StoreError::Format("unsupported metadata format"));
                }
                file
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(LoadedHelpers::default());
            }
            Err(error) => return Err(error.into()),
        };

        let credentials = match self.secrets.load()? {
            Some(text) => {
                let file: CredentialsFile = serde_json::from_str(&text)
                    .map_err(|_| StoreError::Format("credential JSON"))?;
                file.credentials
            }
            None => BTreeMap::new(),
        };

        let mut helpers = Vec::new();
        let mut missing_credentials = Vec::new();
        for meta in metadata.helpers {
            let id = Ident::parse(&meta.id).map_err(|_| StoreError::Format("helper id"))?;
            let fingerprint =
                decode_hex_32(&meta.fingerprint).ok_or(StoreError::Format("fingerprint"))?;
            match credentials.get(&meta.id).cloned() {
                Some(credential) => helpers.push(StoredHelper {
                    id,
                    name: meta.name,
                    version: meta.version,
                    fingerprint,
                    addresses: meta.addresses,
                    permissions: meta.permissions,
                    credential,
                    settings_synced: meta.settings_synced,
                }),
                None => missing_credentials.push(meta.id),
            }
        }
        let selected = metadata
            .selected
            .filter(|id| helpers.iter().any(|helper| helper.id.as_str() == id));
        Ok(LoadedHelpers {
            helpers,
            missing_credentials,
            selected,
        })
    }

    /// Saves the full helper list and selected id.
    pub fn save(&self, helpers: &[StoredHelper], selected: Option<&str>) -> Result<(), StoreError> {
        std::fs::create_dir_all(&self.dir)?;
        let mut metadata = Vec::with_capacity(helpers.len());
        let mut credentials = BTreeMap::new();
        for helper in helpers {
            metadata.push(HelperMetadata {
                id: helper.id.as_str().to_owned(),
                name: helper.name.clone(),
                version: helper.version.clone(),
                fingerprint: encode_hex(&helper.fingerprint),
                addresses: helper.addresses.clone(),
                permissions: helper.permissions,
                settings_synced: helper.settings_synced,
            });
            credentials.insert(helper.id.as_str().to_owned(), helper.credential.clone());
        }
        let credential_file = CredentialsFile { credentials };
        let credential_text = serde_json::to_string(&credential_file)
            .map_err(|_| StoreError::Format("credential JSON"))?;
        self.secrets.save(&credential_text)?;

        let file = MetadataFile {
            format: 1,
            selected: selected.map(str::to_owned),
            helpers: metadata,
        };
        let text =
            serde_json::to_string_pretty(&file).map_err(|_| StoreError::Format("metadata JSON"))?;
        write_atomic(&self.metadata_path(), text.as_bytes())?;
        Ok(())
    }

    /// Removes all helpers and credentials.
    pub fn clear(&self) -> Result<(), StoreError> {
        self.secrets.clear()?;
        match std::fs::remove_file(self.metadata_path()) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    let temp_path = PathBuf::from(temp);
    std::fs::write(&temp_path, bytes)?;
    match std::fs::rename(&temp_path, path) {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = std::fs::remove_file(&temp_path);
            Err(error.into())
        }
    }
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

fn decode_hex_32(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    let bytes = text.as_bytes();
    let mut out = [0u8; 32];
    for (index, pair) in bytes.as_chunks::<2>().0.iter().enumerate() {
        let hi = hex_digit(pair[0])?;
        let lo = hex_digit(pair[1])?;
        out[index] = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::secret_store::PlainFileSecretStore;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(1);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir().join(format!(
                "glance-pairing-store-test-{}-{n}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn sample() -> StoredHelper {
        StoredHelper {
            id: Ident::parse("h0123456789abcdef").unwrap(),
            name: "Test helper".to_owned(),
            version: "0.1.0".to_owned(),
            fingerprint: [0x5a; 32],
            addresses: vec!["192.0.2.10:47800".to_owned()],
            permissions: Permissions {
                view: true,
                media: false,
                actions: true,
            },
            credential: Secret::from_bytes([7; 32]),
            settings_synced: true,
        }
    }

    #[test]
    fn metadata_never_holds_the_credential_and_round_trips() {
        let dir = TempDir::new();
        let store = PairingStore::new(
            &dir.0,
            Box::new(PlainFileSecretStore::new(dir.0.join("secrets.json"))),
        );
        let helper = sample();
        let credential_text = serde_json::to_string(&helper.credential)
            .unwrap()
            .trim_matches('"')
            .to_owned();
        store
            .save(std::slice::from_ref(&helper), Some("h0123456789abcdef"))
            .unwrap();

        let metadata = std::fs::read_to_string(dir.0.join("helpers.json")).unwrap();
        assert!(!metadata.contains(&credential_text));

        let loaded = store.load().unwrap();
        assert_eq!(loaded.selected.as_deref(), Some("h0123456789abcdef"));
        assert_eq!(loaded.helpers.len(), 1);
        let got = &loaded.helpers[0];
        assert_eq!(got.id, helper.id);
        assert_eq!(got.name, "Test helper");
        assert_eq!(got.fingerprint, [0x5a; 32]);
        assert_eq!(got.addresses, helper.addresses);
        assert!(got.credential.matches(&helper.credential));
        assert!(loaded.missing_credentials.is_empty());
        assert!(!format!("{got:?}").contains(&credential_text));
    }

    #[test]
    fn missing_credentials_are_reported_separately() {
        let dir = TempDir::new();
        let secret = dir.0.join("secrets.json");
        let store = PairingStore::new(&dir.0, Box::new(PlainFileSecretStore::new(&secret)));
        let helper = sample();
        store.save(&[helper], Some("h0123456789abcdef")).unwrap();
        std::fs::remove_file(secret).unwrap();
        let loaded = store.load().unwrap();
        assert!(loaded.helpers.is_empty());
        assert_eq!(
            loaded.missing_credentials,
            vec!["h0123456789abcdef".to_owned()]
        );
        assert_eq!(loaded.selected, None);
    }

    #[test]
    fn empty_store_loads_without_error() {
        let dir = TempDir::new();
        let store = PairingStore::new(
            &dir.0,
            Box::new(PlainFileSecretStore::new(dir.0.join("secrets.json"))),
        );
        let loaded = store.load().unwrap();
        assert!(loaded.helpers.is_empty());
        assert_eq!(loaded.selected, None);
    }

    #[test]
    fn clear_removes_metadata_and_credentials_and_is_idempotent() {
        let dir = TempDir::new();
        let store = PairingStore::new(
            &dir.0,
            Box::new(PlainFileSecretStore::new(dir.0.join("secrets.json"))),
        );
        store.save(&[sample()], Some("h0123456789abcdef")).unwrap();
        assert!(dir.0.join("helpers.json").exists());

        store.clear().unwrap();
        assert!(!dir.0.join("helpers.json").exists());
        let loaded = store.load().unwrap();
        assert!(loaded.helpers.is_empty());
        assert!(loaded.missing_credentials.is_empty());
        assert_eq!(loaded.selected, None);

        store.clear().unwrap();
    }

    #[test]
    fn selected_id_that_is_no_longer_paired_is_dropped() {
        let dir = TempDir::new();
        let store = PairingStore::new(
            &dir.0,
            Box::new(PlainFileSecretStore::new(dir.0.join("secrets.json"))),
        );
        store.save(&[sample()], Some("hfedcba9876543210")).unwrap();
        let loaded = store.load().unwrap();
        assert_eq!(loaded.helpers.len(), 1);
        assert_eq!(loaded.selected, None);
    }

    #[test]
    fn damaged_metadata_is_reported_as_a_format_error() {
        let dir = TempDir::new();
        let store = PairingStore::new(
            &dir.0,
            Box::new(PlainFileSecretStore::new(dir.0.join("secrets.json"))),
        );
        let metadata = dir.0.join("helpers.json");

        std::fs::write(&metadata, "{not json").unwrap();
        assert!(matches!(
            store.load(),
            Err(StoreError::Format("metadata JSON"))
        ));

        std::fs::write(&metadata, r#"{"format":2,"selected":null,"helpers":[]}"#).unwrap();
        assert!(matches!(
            store.load(),
            Err(StoreError::Format("unsupported metadata format"))
        ));

        std::fs::write(
            &metadata,
            r#"{"format":1,"selected":null,"helpers":[{"id":"h0123456789abcdef","name":"x","version":"","fingerprint":"zz","addresses":[],"permissions":{}}]}"#,
        )
        .unwrap();
        assert!(matches!(
            store.load(),
            Err(StoreError::Format("fingerprint"))
        ));

        std::fs::write(
            &metadata,
            r#"{"format":1,"selected":null,"helpers":[{"id":"BAD","name":"x","version":"","fingerprint":"5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a","addresses":[],"permissions":{}}]}"#,
        )
        .unwrap();
        assert!(matches!(store.load(), Err(StoreError::Format("helper id"))));
    }

    #[test]
    fn damaged_credential_json_is_reported_as_a_format_error() {
        let dir = TempDir::new();
        let secret = dir.0.join("secrets.json");
        let store = PairingStore::new(&dir.0, Box::new(PlainFileSecretStore::new(&secret)));
        store.save(&[sample()], None).unwrap();
        std::fs::write(&secret, "{not json").unwrap();
        assert!(matches!(
            store.load(),
            Err(StoreError::Format("credential JSON"))
        ));
    }
}
