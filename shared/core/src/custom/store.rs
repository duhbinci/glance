//! Atomic on-disk persistence for custom pages.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::page::{CustomPages, PAGE_FORMAT, PageError};

const STORE_FILE: &str = "custom_pages.json";
/// Largest catalog file read; a valid set of pages stays far below this.
pub const MAX_STORE_BYTES: usize = 4 * 1024 * 1024;
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Errors while loading or saving custom pages.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum StoreError {
    /// Reading or writing the file failed.
    #[error("custom page store I/O failed: {0}")]
    Io(String),
    /// The stored JSON is damaged.
    #[error("custom page store is damaged")]
    Damaged,
    /// The stored file is larger than any valid catalog.
    #[error("custom page store is too large")]
    TooLarge,
    /// The file uses a newer format.
    #[error("custom page store format {0} is not supported")]
    UnsupportedFormat(u32),
    /// The stored pages fail validation.
    #[error(transparent)]
    Invalid(#[from] PageError),
}

impl From<io::Error> for StoreError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.kind().to_string())
    }
}

#[derive(Serialize, Deserialize)]
struct StoredCatalog {
    format: u32,
    #[serde(default)]
    pages: Vec<super::page::CustomPage>,
}

/// File-backed custom page collection in `data_dir/custom_pages.json`.
#[derive(Clone, Debug)]
pub struct CustomPageStore {
    file: PathBuf,
}

impl CustomPageStore {
    /// Creates a store under a data folder.
    pub fn new(data_dir: impl AsRef<Path>) -> Self {
        Self {
            file: data_dir.as_ref().join(STORE_FILE),
        }
    }

    /// Returns the file path.
    pub fn path(&self) -> &Path {
        &self.file
    }

    /// Loads all pages; a missing file means no custom pages yet.
    pub fn load(&self) -> Result<CustomPages, StoreError> {
        let bytes = match fs::read(&self.file) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(CustomPages::new());
            }
            Err(error) => return Err(error.into()),
        };
        if bytes.len() > MAX_STORE_BYTES {
            return Err(StoreError::TooLarge);
        }
        let stored: StoredCatalog =
            serde_json::from_slice(&bytes).map_err(|_| StoreError::Damaged)?;
        if stored.format != PAGE_FORMAT {
            return Err(StoreError::UnsupportedFormat(stored.format));
        }
        let pages = CustomPages {
            pages: stored.pages,
        };
        pages.validate()?;
        Ok(pages)
    }

    /// Saves all pages atomically; validates first so a bad edit never hits disk.
    pub fn save(&self, pages: &CustomPages) -> Result<(), StoreError> {
        pages.validate()?;
        if let Some(parent) = self.file.parent() {
            fs::create_dir_all(parent)?;
        }
        let stored = StoredCatalog {
            format: PAGE_FORMAT,
            pages: pages.pages.clone(),
        };
        let mut bytes = serde_json::to_vec_pretty(&stored).map_err(|_| StoreError::Damaged)?;
        bytes.push(b'\n');
        write_atomic(&self.file, &bytes)?;
        Ok(())
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let name = format!(
        "{}.tmp-{}-{counter}",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("custom_pages"),
        std::process::id()
    );
    let temp = dir.join(name);
    let result = (|| -> io::Result<()> {
        let mut file: File = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&temp);
        return Err(error.into());
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::custom::page::parse_page_toml;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let dir =
            std::env::temp_dir().join(format!("glance-custom-test-{}-{nanos}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn saves_and_loads_pages_and_missing_file_is_empty() {
        let dir = temp_dir();
        let store = CustomPageStore::new(&dir);
        assert!(store.load().unwrap().is_empty());

        let mut pages = CustomPages::new();
        let page = parse_page_toml(
            r#"
name = "Rack"
grid = { columns = 12, rows = 6 }
[[widget]]
type = "value"
at = [0, 0, 4, 2]
label = "CPU"
value = "helper/custom.cpu"
unit = "%"
"#,
        )
        .unwrap();
        pages.import_page(page).unwrap();
        store.save(&pages).unwrap();
        assert_eq!(store.load().unwrap(), pages);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn damaged_and_newer_files_are_reported_without_changing_them() {
        let dir = temp_dir();
        let store = CustomPageStore::new(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(store.path(), "{ bad").unwrap();
        assert_eq!(store.load().unwrap_err(), StoreError::Damaged);
        fs::write(store.path(), "{\"format\": 2, \"pages\": []}").unwrap();
        assert_eq!(store.load().unwrap_err(), StoreError::UnsupportedFormat(2));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn oversized_store_is_refused_before_parsing() {
        let dir = temp_dir();
        let store = CustomPageStore::new(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(store.path(), vec![b' '; MAX_STORE_BYTES + 1]).unwrap();
        assert_eq!(store.load().unwrap_err(), StoreError::TooLarge);
        let _ = fs::remove_dir_all(&dir);
    }
}
