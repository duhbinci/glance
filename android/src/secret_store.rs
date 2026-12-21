//! Secret storage: Android Keystore on the phone, a private file on desktop.
//!
//! Only paired-helper credentials go through this store. Metadata such as helper
//! names, addresses and fingerprints lives in a separate plain file.

use std::fmt;
use std::path::{Path, PathBuf};

/// Error from reading or writing the secret store.
#[derive(Debug)]
pub enum SecretStoreError {
    /// The encrypted file could not be read or written.
    Io(std::io::Error),
    /// The Android Keystore bridge was unavailable or failed.
    Bridge(String),
    /// Stored bytes could not be decrypted with the Keystore key.
    Decrypt,
}

impl fmt::Display for SecretStoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "secret store I/O failed: {error}"),
            Self::Bridge(message) => write!(formatter, "secret store bridge failed: {message}"),
            Self::Decrypt => formatter.write_str("stored secrets could not be decrypted"),
        }
    }
}

impl std::error::Error for SecretStoreError {}

impl From<std::io::Error> for SecretStoreError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

/// Platform secret storage backend.
pub trait SecretStore: Send + Sync {
    /// Loads the stored secret text, or `None` when nothing has been stored yet.
    fn load(&self) -> Result<Option<String>, SecretStoreError>;

    /// Replaces the stored secret text.
    fn save(&self, value: &str) -> Result<(), SecretStoreError>;

    /// Removes stored secrets.
    fn clear(&self) -> Result<(), SecretStoreError>;
}

/// Desktop/test fake: a private file holding plaintext. Not used on Android.
pub struct PlainFileSecretStore {
    path: PathBuf,
}

impl PlainFileSecretStore {
    /// Creates a store backed by one file.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }
}

impl SecretStore for PlainFileSecretStore {
    fn load(&self) -> Result<Option<String>, SecretStoreError> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => Ok(Some(text)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn save(&self, value: &str) -> Result<(), SecretStoreError> {
        write_atomic(&self.path, value.as_bytes())
    }

    fn clear(&self) -> Result<(), SecretStoreError> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }
}

/// Android Keystore AES-GCM store. Encryption happens in Kotlin through the
/// AndroidKeyStore provider; this type only names the app-private file.
#[cfg(target_os = "android")]
pub struct AndroidKeystoreStore {
    path: PathBuf,
}

#[cfg(target_os = "android")]
impl AndroidKeystoreStore {
    /// Creates a Keystore-backed store for one app-private file path.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }
}

#[cfg(target_os = "android")]
impl SecretStore for AndroidKeystoreStore {
    fn load(&self) -> Result<Option<String>, SecretStoreError> {
        if !self.path.exists() {
            return Ok(None);
        }
        let path = self.path.to_string_lossy().into_owned();
        crate::android_bridge::secret_load(&path).map_err(SecretStoreError::Bridge)
    }

    fn save(&self, value: &str) -> Result<(), SecretStoreError> {
        let path = self.path.to_string_lossy().into_owned();
        let ok =
            crate::android_bridge::secret_save(&path, value).map_err(SecretStoreError::Bridge)?;
        if ok {
            Ok(())
        } else {
            Err(SecretStoreError::Bridge(
                "Android Keystore save refused".to_owned(),
            ))
        }
    }

    fn clear(&self) -> Result<(), SecretStoreError> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), SecretStoreError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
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

/// Chooses the data folder used by the app on this platform.
pub fn default_data_dir() -> PathBuf {
    #[cfg(target_os = "android")]
    {
        if let Some(path) = crate::android_bridge::data_dir()
            && !path.is_empty()
        {
            return PathBuf::from(path).join("glance");
        }
        return std::env::temp_dir().join("glance-data");
    }
    #[cfg(not(target_os = "android"))]
    {
        if let Ok(path) = std::env::var("GLANCE_DATA_DIR")
            && !path.is_empty()
        {
            return PathBuf::from(path);
        }
        if let Ok(home) = std::env::var("HOME")
            && !home.is_empty()
        {
            return PathBuf::from(home).join(".local/share/glance");
        }
        std::env::temp_dir().join("glance-data")
    }
}

/// Builds the platform default secret store for the given data folder.
pub fn default_secret_store(data_dir: &Path) -> Box<dyn SecretStore> {
    #[cfg(target_os = "android")]
    {
        Box::new(AndroidKeystoreStore::new(data_dir.join("secrets.bin")))
    }
    #[cfg(not(target_os = "android"))]
    {
        Box::new(PlainFileSecretStore::new(data_dir.join("secrets.json")))
    }
}

/// Builds a platform secret store for one named secret in its own file, so it
/// never shares a file with the calendar or helper credentials.
pub fn named_secret_store(data_dir: &Path, stem: &str) -> Box<dyn SecretStore> {
    #[cfg(target_os = "android")]
    {
        Box::new(AndroidKeystoreStore::new(
            data_dir.join(format!("{stem}.bin")),
        ))
    }
    #[cfg(not(target_os = "android"))]
    {
        Box::new(PlainFileSecretStore::new(
            data_dir.join(format!("{stem}.txt")),
        ))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(1);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let path =
                std::env::temp_dir().join(format!("glance-secret-test-{}-{n}", std::process::id()));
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

    #[test]
    fn plain_store_round_trip_and_clear() {
        let dir = TempDir::new();
        let store = PlainFileSecretStore::new(dir.0.join("secrets.json"));
        assert_eq!(store.load().unwrap(), None);
        store.save("{\"helper\":\"credential\"}").unwrap();
        assert_eq!(
            store.load().unwrap().as_deref(),
            Some("{\"helper\":\"credential\"}")
        );
        store.save("replacement").unwrap();
        assert_eq!(store.load().unwrap().as_deref(), Some("replacement"));
        store.clear().unwrap();
        assert_eq!(store.load().unwrap(), None);
        store.clear().unwrap();
    }

    #[test]
    fn errors_do_not_include_stored_values() {
        let dir = TempDir::new();
        let path = dir.0.join("not-a-file");
        std::fs::create_dir_all(&path).unwrap();
        let store = PlainFileSecretStore::new(path);
        let error = store.save("SUPER-SECRET-VALUE").unwrap_err();
        let text = format!("{error} {error:?}");
        assert!(!text.contains("SUPER-SECRET-VALUE"));
    }
}
