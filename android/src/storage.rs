//! Local storage paths and safe file writes for the Android app and desktop preview.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Writes a file through a temporary sibling and renames it into place.
pub fn write_atomic(path: &Path, contents: &str) -> io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let mut temporary = path.as_os_str().to_os_string();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    fs::write(&temporary, contents)?;
    match fs::rename(&temporary, path) {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = fs::remove_file(&temporary);
            Err(error)
        }
    }
}

/// Desktop preview data directory: `$XDG_DATA_HOME/glance`, else `~/.local/share/glance`.
pub fn default_data_dir() -> Option<PathBuf> {
    if let Some(path) = env::var_os("GLANCE_DATA_DIR")
        && !path.is_empty()
    {
        return Some(PathBuf::from(path));
    }
    if let Some(path) = env::var_os("XDG_DATA_HOME")
        && !path.is_empty()
    {
        return Some(PathBuf::from(path).join("glance"));
    }
    let home = env::var_os("HOME")?;
    if home.is_empty() {
        return None;
    }
    Some(PathBuf::from(home).join(".local/share/glance"))
}

#[cfg(target_os = "android")]
fn read_android_data_dir() -> Option<String> {
    let vm = jni::JavaVM::singleton().ok()?;
    let result = vm.attach_current_thread(|env| -> jni::errors::Result<Option<String>> {
        let class = crate::android_bridge::activity_class_for(env)?;
        let value = env.call_static_method(
            class,
            jni::jni_str!("dataDir"),
            jni::jni_sig!("()Ljava/lang/String;"),
            &[],
        )?;
        let object = value.l()?;
        if object.is_null() {
            return Ok(None);
        }
        let string = env.cast_local::<jni::objects::JString>(object)?;
        let text = string.try_to_string(env)?;
        Ok(if text.is_empty() { None } else { Some(text) })
    });
    match result {
        Ok(value) => value,
        Err(error) => {
            eprintln!("Glance: data directory lookup failed: {error}");
            None
        }
    }
}

/// On Android returns the activity's private files directory through the Kotlin bridge.
/// The native thread can start before `GlanceActivity.onCreate` publishes the activity, so
/// wait briefly for the directory instead of falling back to a temporary location.
#[cfg(target_os = "android")]
pub fn platform_data_dir() -> Option<PathBuf> {
    for attempt in 0..300 {
        if let Some(path) = read_android_data_dir() {
            return Some(PathBuf::from(path));
        }
        if attempt == 299 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    None
}

/// On desktop builds there is no Android files directory.
#[cfg(not(target_os = "android"))]
pub fn platform_data_dir() -> Option<PathBuf> {
    None
}

/// Chooses the Android private directory on the phone, or the desktop directory elsewhere.
pub fn app_data_dir() -> Option<PathBuf> {
    platform_data_dir().or_else(default_data_dir)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_creates_parents_and_replaces_contents() {
        let directory = env::temp_dir().join(format!(
            "glance-storage-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |value| value.as_nanos())
        ));
        let path = directory.join("nested/state.txt");
        write_atomic(&path, "one").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "one");
        write_atomic(&path, "two").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "two");
        assert!(!path.with_extension("txt.tmp").exists());
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn atomic_write_removes_the_temp_file_when_the_rename_fails() {
        let directory = env::temp_dir().join(format!(
            "glance-storage-fail-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |value| value.as_nanos())
        ));
        let target = directory.join("target");
        fs::create_dir_all(&target).unwrap();
        assert!(write_atomic(&target, "data").is_err());
        assert!(!directory.join("target.tmp").exists());
        let _ = fs::remove_dir_all(directory);
    }
}
