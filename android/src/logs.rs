//! App error log: a capped, newest-first record shown on the Settings → Logs page.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// Entries kept at most.
const MAX_ENTRIES: usize = 200;
/// Characters one entry's message may hold.
const MAX_MESSAGE_CHARS: usize = 500;
/// File name of the persisted log inside the data dir.
const FILE_NAME: &str = "logs.json";

/// One recorded error.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LogEntry {
    /// Recording time, e.g. "2026-12-21 21:04".
    pub time: String,
    /// Short lowercase tag, e.g. "calendar".
    pub category: String,
    /// Error text.
    pub message: String,
}

struct LogState {
    entries: Vec<LogEntry>,
    file: Option<PathBuf>,
    initialized: bool,
}

static STATE: OnceLock<Mutex<LogState>> = OnceLock::new();

fn state() -> &'static Mutex<LogState> {
    STATE.get_or_init(|| {
        Mutex::new(LogState {
            entries: Vec::new(),
            file: None,
            initialized: false,
        })
    })
}

fn lock_state() -> std::sync::MutexGuard<'static, LogState> {
    match state().lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// Loads the persisted log from `data_dir` once; later calls are ignored.
pub fn init(data_dir: &Path) {
    let mut guard = lock_state();
    if guard.initialized {
        return;
    }
    let file = data_dir.join(FILE_NAME);
    let entries = std::fs::read_to_string(&file)
        .ok()
        .and_then(|text| serde_json::from_str::<Vec<LogEntry>>(&text).ok())
        .unwrap_or_default();
    guard.entries = entries;
    guard.file = Some(file);
    guard.initialized = true;
}

/// Records one error, newest first, and persists the capped log when a data dir is set.
pub fn record(category: &str, message: impl std::fmt::Display) {
    let text = message.to_string();
    let message = if text.chars().count() > MAX_MESSAGE_CHARS {
        text.chars().take(MAX_MESSAGE_CHARS).collect::<String>()
    } else {
        text
    };
    let entry = LogEntry {
        time: jiff::ZonedDateTime::now()
            .strftime("%Y-%m-%d %H:%M")
            .to_string(),
        category: category.to_owned(),
        message,
    };
    let mut guard = lock_state();
    guard.entries.insert(0, entry);
    guard.entries.truncate(MAX_ENTRIES);
    if let Some(file) = guard.file.clone()
        && let Ok(text) = serde_json::to_string(&guard.entries)
    {
        let _ = std::fs::write(file, text);
    }
}

/// All recorded entries, newest first.
pub fn entries() -> Vec<LogEntry> {
    lock_state().entries.clone()
}

/// Removes every recorded entry and deletes the persisted log file.
pub fn clear() {
    let mut guard = lock_state();
    guard.entries.clear();
    if let Some(file) = guard.file.clone() {
        let _ = std::fs::remove_file(file);
    }
}

#[cfg(test)]
pub(crate) fn reset_for_tests() {
    let mut guard = lock_state();
    *guard = LogState {
        entries: Vec::new(),
        file: None,
        initialized: false,
    };
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(1);
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    /// Serializes tests that reset or inspect the shared log state.
    pub(crate) fn test_guard() -> std::sync::MutexGuard<'static, ()> {
        match TEST_LOCK.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let path =
                std::env::temp_dir().join(format!("glance-logs-test-{}-{n}", std::process::id()));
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
    fn record_keeps_newest_first() {
        let _guard = test_guard();
        reset_for_tests();
        record("order-test", "older");
        record("order-test", "newer");
        let entries = entries();
        let newer = entries
            .iter()
            .position(|entry| entry.category == "order-test" && entry.message == "newer")
            .unwrap();
        let older = entries
            .iter()
            .position(|entry| entry.category == "order-test" && entry.message == "older")
            .unwrap();
        assert!(newer < older);
        let first = &entries[newer];
        assert_eq!(first.time.len(), 16);
        assert_eq!(&first.time[4..5], "-");
        assert_eq!(&first.time[13..14], ":");
    }

    #[test]
    fn record_caps_at_max_entries() {
        let _guard = test_guard();
        reset_for_tests();
        for index in 0..(MAX_ENTRIES + 5) {
            record("cap-test", format!("entry {index}"));
        }
        assert_eq!(entries().len(), MAX_ENTRIES);
    }

    #[test]
    fn clear_empties_the_log_and_removes_the_file() {
        let _guard = test_guard();
        let dir = TempDir::new();
        reset_for_tests();
        init(&dir.0);
        record("clear-test", "marker-entry");
        let file = dir.0.join(FILE_NAME);
        assert!(file.exists());
        clear();
        assert!(
            entries()
                .iter()
                .all(|entry| entry.message != "marker-entry")
        );
        assert!(!file.exists());
    }

    #[test]
    fn persisted_entries_reload_on_init() {
        let _guard = test_guard();
        let dir = TempDir::new();
        reset_for_tests();
        init(&dir.0);
        record("reload-test", "round-trip-marker");
        reset_for_tests();
        init(&dir.0);
        let loaded = entries();
        assert!(
            loaded.iter().any(
                |entry| entry.category == "reload-test" && entry.message == "round-trip-marker"
            )
        );
    }

    #[test]
    fn message_is_truncated_to_max_chars() {
        let _guard = test_guard();
        reset_for_tests();
        let long = "é".repeat(MAX_MESSAGE_CHARS + 25);
        record("truncate-test", long);
        let entries = entries();
        let entry = entries
            .iter()
            .find(|entry| entry.category == "truncate-test")
            .unwrap();
        assert_eq!(entry.message.chars().count(), MAX_MESSAGE_CHARS);
    }

    #[test]
    fn record_before_init_stays_in_memory() {
        let _guard = test_guard();
        reset_for_tests();
        record("memory-test", "no file yet");
        assert!(
            entries()
                .iter()
                .any(|entry| entry.category == "memory-test")
        );
    }
}
