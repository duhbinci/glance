//! In-app update state machine, background checks, checksum verification and install bridge.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use glance_core::update::{
    MAX_MANIFEST_BYTES, UpdateArtifact, UpdateDecision, UpdateManifest, verify_artifact_file,
};

/// Platform operations used by the update flow.
pub trait UpdatePlatform: Send + Sync {
    /// Returns the Android ABI of this install.
    fn abi(&self) -> String;
    /// Returns the app-private cache directory for temporary update files.
    fn cache_dir(&self) -> Result<PathBuf, String>;
    /// Fetches a manifest over HTTPS into `dest`.
    fn fetch_manifest(&self, url: &str, dest: &Path) -> Result<(), String>;
    /// Downloads an APK over HTTPS into `dest`.
    fn download_artifact(&self, url: &str, dest: &Path) -> Result<(), String>;
    /// Opens Android's installer for a verified APK.
    fn install_apk(&self, path: &Path) -> Result<(), String>;
}

/// Production bridge backed by the Android activity.
pub struct SystemPlatform;

impl UpdatePlatform for SystemPlatform {
    fn abi(&self) -> String {
        crate::platform::supported_abi()
    }

    fn cache_dir(&self) -> Result<PathBuf, String> {
        crate::platform::cache_dir().ok_or_else(|| "app cache directory is unavailable".to_owned())
    }

    fn fetch_manifest(&self, url: &str, dest: &Path) -> Result<(), String> {
        crate::platform::fetch_manifest(url, dest)
    }

    fn download_artifact(&self, url: &str, dest: &Path) -> Result<(), String> {
        crate::platform::download_artifact(url, dest)
    }

    fn install_apk(&self, path: &Path) -> Result<(), String> {
        crate::platform::install_apk(path)
    }
}

/// The update currently offered by the manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingUpdate {
    /// Newer semantic version.
    pub version: String,
    /// Release notes from the manifest.
    pub notes: String,
    /// APK selected for this ABI.
    pub artifact: UpdateArtifact,
}

/// Coarse state of the update UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdatePhase {
    /// No check has run yet.
    Idle,
    /// A manifest request is in flight.
    Checking,
    /// Installed version is current.
    UpToDate,
    /// A newer release exists but has no APK for this ABI.
    Unavailable,
    /// A newer APK can be downloaded.
    Available,
    /// The APK is downloading.
    Downloading,
    /// The APK is downloaded and verified.
    Ready,
    /// Android's installer is being opened.
    Installing,
    /// The last operation failed with a readable message.
    Error,
}

/// UI values derived from the update state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateUi {
    /// Current phase.
    pub phase: UpdatePhase,
    /// Short headline.
    pub status: String,
    /// One or two lines of detail.
    pub detail: String,
    /// Download button is usable.
    pub can_download: bool,
    /// Install button is usable.
    pub can_install: bool,
    /// A network or installer operation is in progress.
    pub busy: bool,
}

impl Default for UpdateUi {
    fn default() -> Self {
        Self {
            phase: UpdatePhase::Idle,
            status: "Not checked yet".to_owned(),
            detail: "Tap Check now to look for a newer version.".to_owned(),
            can_download: false,
            can_install: false,
            busy: false,
        }
    }
}

/// Pure update state machine so button transitions and messages can be tested.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateController {
    ui: UpdateUi,
    pending: Option<PendingUpdate>,
    downloaded: Option<PathBuf>,
}

fn clean_message(message: &str) -> String {
    let flattened: String = message
        .chars()
        .map(|character| {
            if character.is_control() || character == '\n' || character == '\r' {
                ' '
            } else {
                character
            }
        })
        .collect();
    let trimmed = flattened.split_whitespace().collect::<Vec<_>>().join(" ");
    if trimmed.chars().count() > 160 {
        let mut short: String = trimmed.chars().take(157).collect();
        short.push_str("...");
        short
    } else {
        trimmed
    }
}

impl Default for UpdateController {
    fn default() -> Self {
        Self::new()
    }
}

impl UpdateController {
    /// Starts in the "not checked" state.
    pub fn new() -> Self {
        Self {
            ui: UpdateUi::default(),
            pending: None,
            downloaded: None,
        }
    }

    /// Returns the current UI values.
    pub fn ui(&self) -> &UpdateUi {
        &self.ui
    }

    /// Returns the offered update, if one is selected.
    pub fn pending(&self) -> Option<&PendingUpdate> {
        self.pending.as_ref()
    }

    /// Returns the verified APK path, if it was downloaded.
    pub fn downloaded_path(&self) -> Option<&Path> {
        self.downloaded.as_deref()
    }

    /// True while a check, download or install action is in flight.
    pub fn is_busy(&self) -> bool {
        self.ui.busy
    }

    /// Moves to the checking state, unless an action is already running.
    pub fn begin_check(&mut self) -> bool {
        if self.is_busy() {
            return false;
        }
        self.pending = None;
        self.downloaded = None;
        self.ui = UpdateUi {
            phase: UpdatePhase::Checking,
            status: "Checking for updates…".to_owned(),
            detail: "Contacting the release source.".to_owned(),
            can_download: false,
            can_install: false,
            busy: true,
        };
        true
    }

    /// Records that the installed version is current.
    pub fn finish_up_to_date(&mut self, current: &str, latest: &str) {
        self.pending = None;
        self.downloaded = None;
        self.ui = UpdateUi {
            phase: UpdatePhase::UpToDate,
            status: "Glance is up to date".to_owned(),
            detail: format!("Installed {current} · latest {latest}"),
            can_download: false,
            can_install: false,
            busy: false,
        };
    }

    /// Records that no APK exists for this phone's ABI.
    pub fn finish_no_artifact(&mut self, latest: &str, abi: &str) {
        self.pending = None;
        self.downloaded = None;
        self.ui = UpdateUi {
            phase: UpdatePhase::Unavailable,
            status: "No update for this device".to_owned(),
            detail: format!("Version {latest} has no APK for {abi}."),
            can_download: false,
            can_install: false,
            busy: false,
        };
    }

    /// Records an available update and the APK chosen for this ABI.
    pub fn finish_available(&mut self, pending: PendingUpdate) {
        let detail = if pending.notes.trim().is_empty() {
            format!(
                "Version {} is ready to download for {}.",
                pending.version, pending.artifact.abi
            )
        } else {
            clean_message(&pending.notes)
        };
        self.ui = UpdateUi {
            phase: UpdatePhase::Available,
            status: format!("Update {} is available", pending.version),
            detail,
            can_download: true,
            can_install: false,
            busy: false,
        };
        self.pending = Some(pending);
        self.downloaded = None;
    }

    /// Records a failed check.
    pub fn fail_check(&mut self, message: &str) {
        let detail = clean_message(message);
        crate::logs::record("update", format!("Update check failed: {detail}"));
        self.pending = None;
        self.downloaded = None;
        self.ui = UpdateUi {
            phase: UpdatePhase::Error,
            status: "Update check failed".to_owned(),
            detail,
            can_download: false,
            can_install: false,
            busy: false,
        };
    }

    /// Moves to downloading if a verified candidate is selected.
    pub fn begin_download(&mut self) -> bool {
        // Also after a failed download, where the button offers another try.
        if self.is_busy() || !self.ui.can_download {
            return false;
        }
        let Some(pending) = &self.pending else {
            return false;
        };
        let detail = format!(
            "Fetching Glance {} for {}.",
            pending.version, pending.artifact.abi
        );
        self.ui = UpdateUi {
            phase: UpdatePhase::Downloading,
            status: "Downloading update…".to_owned(),
            detail,
            can_download: false,
            can_install: false,
            busy: true,
        };
        true
    }

    /// Records that the APK was downloaded and verified.
    pub fn finish_download_ready(&mut self, path: PathBuf) {
        let Some(pending) = &self.pending else {
            self.fail_download("No update is selected.");
            return;
        };
        self.ui = UpdateUi {
            phase: UpdatePhase::Ready,
            status: format!("Glance {} is ready", pending.version),
            detail: "Tap Install to open Android's installer.".to_owned(),
            can_download: false,
            can_install: true,
            busy: false,
        };
        self.downloaded = Some(path);
    }

    /// Records a failed download or checksum check, allowing a retry.
    pub fn fail_download(&mut self, message: &str) {
        let detail = clean_message(message);
        crate::logs::record("update", format!("Download failed: {detail}"));
        self.downloaded = None;
        self.ui = UpdateUi {
            phase: UpdatePhase::Error,
            status: "Download failed".to_owned(),
            detail,
            can_download: self.pending.is_some(),
            can_install: false,
            busy: false,
        };
    }

    /// Moves to installing if a verified APK is ready.
    pub fn begin_install(&mut self) -> bool {
        // Also after a failed or cancelled install, where the button offers another try.
        if self.is_busy() || !self.ui.can_install || self.downloaded.is_none() {
            return false;
        }
        self.ui = UpdateUi {
            phase: UpdatePhase::Installing,
            status: "Opening Android installer…".to_owned(),
            detail: "Confirm the update. Saved settings, accounts, pages and paired helpers stay in place."
                .to_owned(),
            can_download: false,
            can_install: false,
            busy: true,
        };
        true
    }

    /// Records that Android's installer accepted the session.
    pub fn finish_install_launched(&mut self) {
        self.ui = UpdateUi {
            phase: UpdatePhase::Installing,
            status: "Installer opened".to_owned(),
            detail: "Confirm in Android's installer. The update installs over this version and keeps app data."
                .to_owned(),
            can_download: false,
            // Closing the installer reports nothing, so the button stays usable.
            can_install: self.downloaded.is_some(),
            busy: false,
        };
    }

    /// Records a failed install and allows retrying the verified APK.
    pub fn fail_install(&mut self, message: &str) {
        let detail = clean_message(message);
        crate::logs::record("update", format!("Install failed: {detail}"));
        self.ui = UpdateUi {
            phase: UpdatePhase::Error,
            status: "Install failed".to_owned(),
            detail,
            can_download: false,
            can_install: self.downloaded.is_some(),
            busy: false,
        };
    }
}

/// Outcome of a background update check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckResult {
    /// Installed version is current.
    UpToDate {
        /// Latest version offered.
        latest: String,
    },
    /// A newer version and matching APK are available.
    Available {
        /// Newer version.
        version: String,
        /// Release notes.
        notes: String,
        /// Selected APK.
        artifact: UpdateArtifact,
    },
    /// A newer release has no APK for this phone's ABI.
    NoArtifact {
        /// Newer version.
        latest: String,
        /// Phone ABI.
        abi: String,
    },
    /// The check or manifest validation failed.
    Failed {
        /// Readable failure text.
        message: String,
    },
}

/// Fetches and validates a manifest, then compares it with the installed version.
pub fn check_for_update(
    platform: &dyn UpdatePlatform,
    manifest_url: &str,
    current_version: &str,
) -> CheckResult {
    if manifest_url.trim().is_empty() {
        return CheckResult::Failed {
            message: "No update manifest URL is configured.".to_owned(),
        };
    }
    let cache = match platform.cache_dir() {
        Ok(path) => path,
        Err(error) => {
            return CheckResult::Failed {
                message: format!("Could not open app cache: {error}"),
            };
        }
    };
    if let Err(error) = fs::create_dir_all(&cache) {
        return CheckResult::Failed {
            message: format!("Could not create app cache: {error}"),
        };
    }
    let manifest_path = cache.join("glance-update-manifest.json");
    if let Err(error) = platform.fetch_manifest(manifest_url, &manifest_path) {
        return CheckResult::Failed {
            message: format!("Could not check for updates: {error}"),
        };
    }
    let bytes = match fs::read(&manifest_path) {
        Ok(bytes) => bytes,
        Err(error) => {
            return CheckResult::Failed {
                message: format!("Could not read update manifest: {error}"),
            };
        }
    };
    if bytes.len() > MAX_MANIFEST_BYTES {
        return CheckResult::Failed {
            message: "Update manifest is too large.".to_owned(),
        };
    }
    let manifest = match UpdateManifest::parse(&bytes) {
        Ok(manifest) => manifest,
        Err(error) => {
            return CheckResult::Failed {
                message: format!("Invalid update manifest: {error}"),
            };
        }
    };
    match manifest.evaluate(current_version, &platform.abi()) {
        Ok(UpdateDecision::UpToDate { latest, .. }) => CheckResult::UpToDate {
            latest: latest.to_string(),
        },
        Ok(UpdateDecision::Available {
            latest,
            artifact,
            notes,
            ..
        }) => CheckResult::Available {
            version: latest.to_string(),
            notes,
            artifact,
        },
        Ok(UpdateDecision::NoArtifact { latest, abi }) => CheckResult::NoArtifact {
            latest: latest.to_string(),
            abi,
        },
        Err(error) => CheckResult::Failed {
            message: format!("Could not compare update versions: {error}"),
        },
    }
}

fn safe_version(version: &str) -> String {
    let cleaned: String = version
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '.' || character == '-' {
                character
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    if cleaned.is_empty() {
        "update".to_owned()
    } else {
        cleaned
    }
}

fn artifact_path(cache: &Path, version: &str) -> PathBuf {
    cache.join(format!("glance-update-{}.apk", safe_version(version)))
}

/// Returns the APK of an earlier download when it is still in the cache and intact.
pub fn cached_update(platform: &dyn UpdatePlatform, pending: &PendingUpdate) -> Option<PathBuf> {
    let path = artifact_path(&platform.cache_dir().ok()?, &pending.version);
    verify_artifact_file(&path, &pending.artifact).ok()?;
    Some(path)
}

/// Removes APKs of other versions, so that the cache holds one at most.
fn remove_other_downloads(cache: &Path, keep: &Path) {
    let Ok(entries) = fs::read_dir(cache) else {
        return;
    };
    for path in entries.flatten().map(|entry| entry.path()) {
        let is_update = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("glance-update-") && name.ends_with(".apk"));
        if is_update && path != keep {
            let _ = fs::remove_file(path);
        }
    }
}

/// Downloads an APK and verifies its exact size and SHA-256 before returning its path.
/// An intact earlier download is used again.
pub fn download_and_verify_update(
    platform: &dyn UpdatePlatform,
    pending: &PendingUpdate,
) -> Result<PathBuf, String> {
    if let Some(path) = cached_update(platform, pending) {
        return Ok(path);
    }
    let cache = platform
        .cache_dir()
        .map_err(|error| format!("Could not open app cache: {error}"))?;
    fs::create_dir_all(&cache).map_err(|error| format!("Could not create app cache: {error}"))?;
    let path = artifact_path(&cache, &pending.version);
    remove_other_downloads(&cache, &path);
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(format!("Could not clear old download: {error}")),
    }
    if let Err(error) = platform.download_artifact(&pending.artifact.url, &path) {
        let _ = fs::remove_file(&path);
        return Err(format!("Download failed: {error}"));
    }
    if let Err(error) = verify_artifact_file(&path, &pending.artifact) {
        let _ = fs::remove_file(&path);
        return Err(format!("Update file check failed: {error}"));
    }
    Ok(path)
}

/// Opens Android's installer for a previously verified APK.
pub fn install_downloaded_update(platform: &dyn UpdatePlatform, path: &Path) -> Result<(), String> {
    platform.install_apk(path)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use glance_core::update::sha256_hex_bytes;
    use std::sync::Mutex;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct FakePlatform {
        abi: &'static str,
        cache: PathBuf,
        manifest: Vec<u8>,
        download: Vec<u8>,
        fetched_url: Mutex<Option<String>>,
        installed: Mutex<Option<PathBuf>>,
    }

    impl UpdatePlatform for FakePlatform {
        fn abi(&self) -> String {
            self.abi.to_owned()
        }

        fn cache_dir(&self) -> Result<PathBuf, String> {
            Ok(self.cache.clone())
        }

        fn fetch_manifest(&self, url: &str, dest: &Path) -> Result<(), String> {
            *self.fetched_url.lock().unwrap() = Some(url.to_owned());
            fs::write(dest, &self.manifest).map_err(|error| error.to_string())
        }

        fn download_artifact(&self, _url: &str, dest: &Path) -> Result<(), String> {
            fs::write(dest, &self.download).map_err(|error| error.to_string())
        }

        fn install_apk(&self, path: &Path) -> Result<(), String> {
            *self.installed.lock().unwrap() = Some(path.to_path_buf());
            Ok(())
        }
    }

    fn temp_cache(name: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "glance-update-flow-{}-{name}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn manifest_for(download: &[u8], abi: &str) -> Vec<u8> {
        format!(
            r#"{{
                "schema": 1,
                "version": "0.2.0",
                "notes": "Keeps all settings",
                "artifacts": [{{
                    "abi": "{abi}",
                    "url": "https://example.invalid/glance.apk",
                    "sha256": "{}",
                    "size": {}
                }}]
            }}"#,
            sha256_hex_bytes(download),
            download.len()
        )
        .into_bytes()
    }

    fn fake(name: &str, abi: &'static str) -> FakePlatform {
        let cache = temp_cache(name);
        let download = b"apk-bytes".to_vec();
        FakePlatform {
            abi,
            cache,
            manifest: manifest_for(&download, abi),
            download,
            fetched_url: Mutex::new(None),
            installed: Mutex::new(None),
        }
    }

    #[test]
    fn controller_walks_available_download_install_states() {
        let mut controller = UpdateController::new();
        assert_eq!(controller.ui().phase, UpdatePhase::Idle);
        assert!(controller.begin_check());
        assert!(controller.is_busy());
        assert!(!controller.begin_check());

        let artifact = UpdateArtifact {
            abi: "arm64-v8a".to_owned(),
            url: "https://example.invalid/glance.apk".to_owned(),
            sha256: sha256_hex_bytes(b"apk"),
            size: 3,
            signer_sha256: None,
            signature: None,
        };
        controller.finish_available(PendingUpdate {
            version: "0.2.0".to_owned(),
            notes: String::new(),
            artifact,
        });
        assert_eq!(controller.ui().phase, UpdatePhase::Available);
        assert_eq!(controller.ui().status, "Update 0.2.0 is available");
        assert_eq!(
            controller.ui().detail,
            "Version 0.2.0 is ready to download for arm64-v8a."
        );
        assert!(controller.ui().can_download);
        assert!(controller.begin_download());
        assert_eq!(controller.ui().phase, UpdatePhase::Downloading);
        assert!(!controller.ui().can_download);
        controller.finish_download_ready(PathBuf::from("/tmp/glance.apk"));
        assert_eq!(controller.ui().phase, UpdatePhase::Ready);
        assert!(controller.ui().can_install);
        assert!(controller.begin_install());
        controller.finish_install_launched();
        assert!(!controller.ui().busy);
        assert_eq!(controller.ui().status, "Installer opened");
        assert!(
            controller.begin_install(),
            "a closed installer can be opened again"
        );

        let mut retry = UpdateController::new();
        retry.finish_up_to_date("0.1.0", "0.1.0");
        assert_eq!(retry.ui().status, "Glance is up to date");
        retry.finish_no_artifact("0.2.0", "x86_64");
        assert_eq!(retry.ui().status, "No update for this device");
        retry.fail_check("offline\nnetwork");
        assert_eq!(retry.ui().detail, "offline network");
        retry.fail_download("bad digest");
        assert!(!retry.ui().can_download);
    }

    #[test]
    fn check_and_download_use_verified_artifact() {
        let platform = fake("success", "arm64-v8a");
        let result = check_for_update(&platform, "https://example.invalid/manifest.json", "0.1.0");
        match result {
            CheckResult::Available {
                version,
                notes,
                artifact,
            } => {
                assert_eq!(version, "0.2.0");
                assert_eq!(notes, "Keeps all settings");
                assert_eq!(artifact.abi, "arm64-v8a");
                let pending = PendingUpdate {
                    version,
                    notes,
                    artifact,
                };
                let path = download_and_verify_update(&platform, &pending).unwrap();
                assert_eq!(fs::read(&path).unwrap(), b"apk-bytes");
                install_downloaded_update(&platform, &path).unwrap();
                assert_eq!(
                    platform.installed.lock().unwrap().as_deref(),
                    Some(path.as_path())
                );
                let _ = fs::remove_file(path);
            }
            other => panic!("unexpected check result: {other:?}"),
        }
        assert_eq!(
            platform.fetched_url.lock().unwrap().as_deref(),
            Some("https://example.invalid/manifest.json")
        );
        assert!(matches!(
            check_for_update(&platform, "https://example.invalid/manifest.json", "0.2.0"),
            CheckResult::UpToDate { latest } if latest == "0.2.0"
        ));
        let _ = fs::remove_dir_all(platform.cache);
    }

    #[test]
    fn missing_url_unknown_abi_and_bad_manifest_are_reported() {
        let platform = FakePlatform {
            manifest: manifest_for(b"apk-bytes", "arm64-v8a"),
            ..fake("no-abi", "x86_64")
        };
        assert!(matches!(
            check_for_update(&platform, "", "0.1.0"),
            CheckResult::Failed { message } if message.contains("No update manifest URL")
        ));
        assert!(matches!(
            check_for_update(&platform, "https://example.invalid/m.json", "0.1.0"),
            CheckResult::NoArtifact { latest, abi } if latest == "0.2.0" && abi == "x86_64"
        ));
        let missing = check_for_update(
            &FakePlatform {
                manifest: b"bad json".to_vec(),
                ..platform
            },
            "https://example.invalid/m.json",
            "0.1.0",
        );
        assert!(
            matches!(missing, CheckResult::Failed { message } if message.contains("Invalid update manifest"))
        );
    }

    #[test]
    fn corrupt_download_is_rejected_and_removed() {
        let valid = fake("valid", "arm64-v8a");
        let pending = match check_for_update(&valid, "https://example.invalid/m.json", "0.1.0") {
            CheckResult::Available {
                version,
                notes,
                artifact,
            } => PendingUpdate {
                version,
                notes,
                artifact,
            },
            other => panic!("unexpected check result: {other:?}"),
        };
        let mut corrupt = fake("corrupt", "arm64-v8a");
        corrupt.download = b"different".to_vec();
        let error = download_and_verify_update(&corrupt, &pending).unwrap_err();
        assert!(error.contains("Update file check failed"));
        let path = corrupt
            .cache
            .join(format!("glance-update-{}.apk", pending.version));
        assert!(!path.exists());
        let _ = fs::remove_dir_all(valid.cache);
        let _ = fs::remove_dir_all(corrupt.cache);
    }

    #[test]
    fn an_intact_download_is_used_again() {
        let mut platform = fake("cached", "arm64-v8a");
        let pending = PendingUpdate {
            version: "0.2.0".to_owned(),
            notes: String::new(),
            artifact: UpdateArtifact {
                abi: "arm64-v8a".to_owned(),
                url: "https://example.invalid/glance.apk".to_owned(),
                sha256: sha256_hex_bytes(b"apk-bytes"),
                size: 9,
                signer_sha256: None,
                signature: None,
            },
        };
        let older = platform.cache.join("glance-update-0.1.0.apk");
        fs::write(&older, b"older").unwrap();
        assert!(cached_update(&platform, &pending).is_none());
        let path = download_and_verify_update(&platform, &pending).unwrap();
        assert!(!older.exists());

        // From here on the network only has garbage.
        platform.download = b"different".to_vec();
        assert_eq!(cached_update(&platform, &pending).as_ref(), Some(&path));
        assert_eq!(
            download_and_verify_update(&platform, &pending).as_ref(),
            Ok(&path)
        );

        // A damaged file is not used.
        fs::write(&path, b"apk-bytez").unwrap();
        assert!(cached_update(&platform, &pending).is_none());
        assert!(download_and_verify_update(&platform, &pending).is_err());
        let _ = fs::remove_dir_all(platform.cache);
    }

    #[test]
    fn safe_version_replaces_path_separators() {
        assert_eq!(safe_version("0.2.0-rc.1"), "0.2.0-rc.1");
        assert_eq!(safe_version("../../x"), ".._.._x");
        assert_eq!(safe_version(""), "update");
    }

    #[test]
    fn controller_refuses_steps_out_of_order_and_recovers_from_errors() {
        let mut controller = UpdateController::new();
        assert!(!controller.begin_download());
        assert!(!controller.begin_install());
        controller.finish_download_ready(PathBuf::from("x.apk"));
        assert_eq!(controller.ui().status, "Download failed");
        assert_eq!(controller.ui().detail, "No update is selected.");
        assert!(!controller.ui().can_download);

        let artifact = UpdateArtifact {
            abi: "arm64-v8a".to_owned(),
            url: "https://example.invalid/glance.apk".to_owned(),
            sha256: sha256_hex_bytes(b"apk"),
            size: 3,
            signer_sha256: None,
            signature: None,
        };
        let pending = || PendingUpdate {
            version: "1.0.0".to_owned(),
            notes: "notes".to_owned(),
            artifact: artifact.clone(),
        };
        assert!(controller.begin_check());
        controller.finish_available(pending());
        assert!(controller.begin_download());
        controller.fail_download("offline");
        assert_eq!(controller.ui().status, "Download failed");
        assert!(controller.begin_download(), "the pending update can retry");
        controller.fail_download("offline");

        assert!(controller.begin_check());
        assert!(controller.pending().is_none());
        controller.finish_available(pending());
        assert!(controller.begin_download());
        controller.finish_download_ready(PathBuf::from("x.apk"));
        assert_eq!(controller.downloaded_path(), Some(Path::new("x.apk")));
        assert!(controller.begin_install());
        controller.fail_install("no installer");
        assert_eq!(controller.ui().status, "Install failed");
        assert!(
            controller.begin_install(),
            "Install works again after a failure"
        );

        let mut up_to_date = UpdateController::new();
        up_to_date.finish_up_to_date("1.0.0", "1.0.0");
        assert!(!up_to_date.begin_download());
        assert!(!up_to_date.begin_install());
    }
}
