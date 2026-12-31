//! Settings and About page wiring: persistence, update buttons and background work.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use glance_core::Timestamp;
use glance_core::about::{APP_VERSION, FONT_NOTICE, LICENCE_SUMMARY, SLINT_NOTICE};
use glance_core::settings::{AppSettings, SettingsStore, UpdateSettings};
use slint::{ComponentHandle, SharedString, Weak};

use crate::GlanceApp;
use crate::cli::Options;
use crate::update::{
    CheckResult, PendingUpdate, SystemPlatform, UpdateController, UpdatePlatform, cached_update,
    check_for_update, download_and_verify_update, install_downloaded_update,
};

struct SettingsData {
    store: Option<SettingsStore>,
    settings: AppSettings,
    update: UpdateController,
    reset_confirm: bool,
    storage_status: String,
    dirty: bool,
}

/// Shared handle used by the runtime and the Settings/About page for one settings store.
#[derive(Clone)]
pub struct SettingsHandle {
    shared: Arc<Mutex<SettingsData>>,
}

impl SettingsHandle {
    /// Opens the persisted settings for `options` and falls back to in-memory defaults.
    pub fn open(options: &Options) -> Self {
        let data_dir = options.data_dir.clone().or_else(crate::platform::files_dir);
        let mut storage_status = String::new();
        let mut store = None;
        let mut settings = AppSettings::default();
        if let Some(dir) = data_dir {
            match SettingsStore::open(&dir) {
                Ok(opened) => {
                    settings = opened.settings().clone();
                    store = Some(opened);
                }
                Err(error) => {
                    let message = format!("Settings unavailable: {error}");
                    crate::logs::record("settings", &message);
                    storage_status = message;
                }
            }
        }
        Self {
            shared: Arc::new(Mutex::new(SettingsData {
                store,
                settings,
                update: UpdateController::new(),
                reset_confirm: false,
                storage_status,
                dirty: false,
            })),
        }
    }

    /// Current settings snapshot.
    pub fn settings(&self) -> AppSettings {
        lock_data(&self.shared).settings.clone()
    }

    /// Applies an edit, saves it atomically and marks the runtime to refresh.
    pub fn update(&self, edit: impl FnOnce(&mut AppSettings)) -> Result<AppSettings, String> {
        let mut data = lock_data(&self.shared);
        let mut candidate = data.settings.clone();
        edit(&mut candidate);
        let save_result = data
            .store
            .as_mut()
            .map(|store| store.save(candidate.clone()));
        match save_result {
            Some(Ok(())) => {
                data.settings = candidate;
                data.storage_status = "Settings saved.".to_owned();
            }
            Some(Err(error)) => {
                let message = format!("Could not save settings: {error}");
                crate::logs::record("settings", &message);
                data.storage_status = message.clone();
                return Err(message);
            }
            None => {
                data.settings = candidate;
                if data.storage_status.is_empty() {
                    data.storage_status = "Settings changed for this session.".to_owned();
                }
            }
        }
        data.dirty = true;
        Ok(data.settings.clone())
    }

    /// True once after settings changed outside a direct runtime callback.
    pub fn take_dirty(&self) -> bool {
        let mut data = lock_data(&self.shared);
        std::mem::take(&mut data.dirty)
    }
}

fn lock_data(shared: &Arc<Mutex<SettingsData>>) -> MutexGuard<'_, SettingsData> {
    shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn apply_ui(ui: &GlanceApp, data: &SettingsData) {
    let update = data.update.ui();
    ui.set_settings_app_version(SharedString::from(APP_VERSION));
    ui.set_settings_licence_text(SharedString::from(LICENCE_SUMMARY));
    ui.set_settings_slint_notice(SharedString::from(SLINT_NOTICE));
    ui.set_settings_font_notice(SharedString::from(FONT_NOTICE));
    ui.set_settings_update_status(SharedString::from(update.status.clone()));
    ui.set_settings_update_detail(SharedString::from(update.detail.clone()));
    ui.set_settings_can_download(update.can_download);
    ui.set_settings_can_install(update.can_install);
    ui.set_settings_busy(update.busy);
    ui.set_settings_auto_check(data.settings.updates.auto_check);
    ui.set_settings_reset_confirm(data.reset_confirm);
    ui.set_settings_storage_status(SharedString::from(data.storage_status.clone()));
}

fn refresh_from_shared(ui: &GlanceApp, shared: &Arc<Mutex<SettingsData>>) {
    let data = lock_data(shared);
    apply_ui(ui, &data);
}

fn mark_checked(data: &mut SettingsData, now: Timestamp) {
    data.settings.updates.last_checked = Some(now.to_string());
    let candidate = data.settings.clone();
    let save_result = data.store.as_mut().map(|store| store.save(candidate));
    match save_result {
        Some(Ok(())) | None => {}
        Some(Err(error)) => {
            let message = format!("Could not save settings: {error}");
            crate::logs::record("settings", &message);
            data.storage_status = message;
        }
    }
}

fn complete_check(data: &mut SettingsData, result: CheckResult, now: Timestamp) {
    match result {
        CheckResult::UpToDate { latest } => {
            data.update.finish_up_to_date(APP_VERSION, &latest);
            mark_checked(data, now);
        }
        CheckResult::Available {
            version,
            notes,
            artifact,
        } => {
            data.update.finish_available(PendingUpdate {
                version,
                notes,
                artifact,
            });
            mark_checked(data, now);
        }
        CheckResult::NoArtifact { latest, abi } => {
            data.update.finish_no_artifact(&latest, &abi);
            mark_checked(data, now);
        }
        CheckResult::Failed { message } => data.update.fail_check(&message),
    }
}

fn spawn_check(
    weak: Weak<GlanceApp>,
    shared: Arc<Mutex<SettingsData>>,
    platform: Arc<dyn UpdatePlatform>,
    manifest_url: String,
) {
    std::thread::spawn(move || {
        let result = check_for_update(platform.as_ref(), &manifest_url, APP_VERSION);
        // Android restarts the app when it is allowed to install; the download outlives that.
        let cached = match &result {
            CheckResult::Available {
                version,
                notes,
                artifact,
            } => cached_update(
                platform.as_ref(),
                &PendingUpdate {
                    version: version.clone(),
                    notes: notes.clone(),
                    artifact: artifact.clone(),
                },
            ),
            _ => None,
        };
        let _ = slint::invoke_from_event_loop(move || {
            let mut data = lock_data(&shared);
            complete_check(&mut data, result, Timestamp::now());
            if let Some(path) = cached {
                data.update.finish_download_ready(path);
            }
            if let Some(ui) = weak.upgrade() {
                apply_ui(&ui, &data);
            }
        });
    });
}

fn spawn_download(
    weak: Weak<GlanceApp>,
    shared: Arc<Mutex<SettingsData>>,
    platform: Arc<dyn UpdatePlatform>,
    pending: PendingUpdate,
) {
    std::thread::spawn(move || {
        let result = download_and_verify_update(platform.as_ref(), &pending);
        let _ = slint::invoke_from_event_loop(move || {
            let mut data = lock_data(&shared);
            match result {
                Ok(path) => data.update.finish_download_ready(path),
                Err(message) => data.update.fail_download(&message),
            }
            if let Some(ui) = weak.upgrade() {
                apply_ui(&ui, &data);
            }
        });
    });
}

fn spawn_install(
    weak: Weak<GlanceApp>,
    shared: Arc<Mutex<SettingsData>>,
    platform: Arc<dyn UpdatePlatform>,
    path: PathBuf,
) {
    std::thread::spawn(move || {
        let result = install_downloaded_update(platform.as_ref(), &path);
        let _ = slint::invoke_from_event_loop(move || {
            let mut data = lock_data(&shared);
            match result {
                Ok(()) => data.update.finish_install_launched(),
                Err(message) => data.update.fail_install(&message),
            }
            if let Some(ui) = weak.upgrade() {
                apply_ui(&ui, &data);
            }
        });
    });
}

fn trigger_check(
    ui: &GlanceApp,
    shared: &Arc<Mutex<SettingsData>>,
    platform: &Arc<dyn UpdatePlatform>,
    weak: &Weak<GlanceApp>,
) {
    let started = {
        let mut data = lock_data(shared);
        data.reset_confirm = false;
        data.update.begin_check()
    };
    if !started {
        return;
    }
    apply_ui(ui, &lock_data(shared));
    let manifest_url = lock_data(shared).settings.updates.manifest_url.clone();
    spawn_check(
        weak.clone(),
        Arc::clone(shared),
        Arc::clone(platform),
        manifest_url,
    );
}

/// Applies About/update values and wires the Settings/About callbacks around a shared handle.
pub fn attach(ui: &GlanceApp, handle: SettingsHandle) {
    let platform: Arc<dyn UpdatePlatform> = Arc::new(SystemPlatform);
    let shared = handle.shared;
    apply_ui(ui, &lock_data(&shared));

    let weak = ui.as_weak();
    {
        let weak = weak.clone();
        let shared = Arc::clone(&shared);
        let platform = Arc::clone(&platform);
        ui.on_settings_check_updates(move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            trigger_check(&ui, &shared, &platform, &weak);
        });
    }
    {
        let weak = weak.clone();
        let shared = Arc::clone(&shared);
        let platform = Arc::clone(&platform);
        ui.on_settings_download_update(move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let pending = {
                let mut data = lock_data(&shared);
                data.reset_confirm = false;
                if data.update.begin_download() {
                    data.update.pending().cloned()
                } else {
                    None
                }
            };
            let Some(pending) = pending else {
                return;
            };
            refresh_from_shared(&ui, &shared);
            spawn_download(
                weak.clone(),
                Arc::clone(&shared),
                Arc::clone(&platform),
                pending,
            );
        });
    }
    {
        let weak = weak.clone();
        let shared = Arc::clone(&shared);
        let platform = Arc::clone(&platform);
        ui.on_settings_install_update(move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let path = {
                let mut data = lock_data(&shared);
                data.reset_confirm = false;
                if data.update.begin_install() {
                    data.update.downloaded_path().map(PathBuf::from)
                } else {
                    None
                }
            };
            let Some(path) = path else {
                return;
            };
            refresh_from_shared(&ui, &shared);
            spawn_install(
                weak.clone(),
                Arc::clone(&shared),
                Arc::clone(&platform),
                path,
            );
        });
    }
    {
        let weak = weak.clone();
        let shared = Arc::clone(&shared);
        ui.on_settings_toggle_auto_check(move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let mut data = lock_data(&shared);
            data.reset_confirm = false;
            let mut candidate = data.settings.clone();
            candidate.updates.auto_check = !candidate.updates.auto_check;
            let save_result = data
                .store
                .as_mut()
                .map(|store| store.save(candidate.clone()));
            match save_result {
                Some(Ok(())) => {
                    data.settings = candidate;
                    data.storage_status = "Settings saved.".to_owned();
                    data.dirty = true;
                }
                Some(Err(error)) => {
                    let message = format!("Could not save settings: {error}");
                    crate::logs::record("settings", &message);
                    data.storage_status = message;
                }
                None => {
                    data.settings = candidate;
                    if data.storage_status.is_empty() {
                        data.storage_status = "Settings changed for this session.".to_owned();
                    }
                }
            }
            apply_ui(&ui, &data);
        });
    }
    {
        let weak = weak.clone();
        let shared = Arc::clone(&shared);
        ui.on_settings_reset_requested(move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let mut data = lock_data(&shared);
            if !data.reset_confirm {
                data.reset_confirm = true;
                data.storage_status =
                    "Tap again to reset the update settings. Nothing else changes.".to_owned();
                apply_ui(&ui, &data);
                return;
            }
            data.reset_confirm = false;
            // Only the updates: this row sits below Install, and cities or Home are not its business.
            let mut candidate = data.settings.clone();
            candidate.updates = UpdateSettings::default();
            let save_result = data
                .store
                .as_mut()
                .map(|store| store.save(candidate.clone()));
            match save_result {
                Some(Ok(())) | None => {
                    data.settings = candidate;
                    data.update = UpdateController::new();
                    data.storage_status = "Update settings reset.".to_owned();
                    data.dirty = true;
                }
                Some(Err(error)) => {
                    let message = format!("Could not reset settings: {error}");
                    crate::logs::record("settings", &message);
                    data.storage_status = message;
                }
            }
            apply_ui(&ui, &data);
        });
    }

    #[cfg(target_os = "android")]
    {
        use glance_core::settings::{AUTO_CHECK_INTERVAL_SECONDS, auto_check_due};
        let due = {
            let data = lock_data(&shared);
            data.settings.updates.auto_check
                && auto_check_due(
                    data.settings.updates.last_checked.as_deref(),
                    Timestamp::now(),
                    AUTO_CHECK_INTERVAL_SECONDS,
                )
        };
        if due {
            trigger_check(ui, &shared, &platform, &weak);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use glance_core::settings::SETTINGS_FILE;
    use glance_core::update::UpdateArtifact;

    use crate::test_platform::test_ui;

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir()
                .join(format!("glance-settings-test-{}-{n}", std::process::id()));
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

    fn options(dir: &TempDir) -> Options {
        Options {
            data_dir: Some(dir.0.clone()),
            ..Options::default()
        }
    }

    fn data(dir: Option<&TempDir>) -> SettingsData {
        SettingsData {
            store: dir.map(|dir| SettingsStore::open(&dir.0).unwrap()),
            settings: AppSettings::default(),
            update: UpdateController::new(),
            reset_confirm: false,
            storage_status: String::new(),
            dirty: false,
        }
    }

    #[test]
    fn open_loads_saved_settings_and_update_persists_and_marks_dirty() {
        let dir = TempDir::new();
        let handle = SettingsHandle::open(&options(&dir));
        assert!(handle.settings().updates.auto_check);
        assert!(!handle.take_dirty());

        let updated = handle
            .update(|settings| settings.updates.auto_check = false)
            .unwrap();
        assert!(!updated.updates.auto_check);
        assert!(handle.take_dirty());
        assert!(!handle.take_dirty(), "dirty clears after it is taken");

        let reopened = SettingsHandle::open(&options(&dir));
        assert!(!reopened.settings().updates.auto_check);
    }

    #[test]
    fn without_a_data_dir_edits_stay_in_memory() {
        let handle = SettingsHandle::open(&Options::default());
        let updated = handle
            .update(|settings| settings.clock.twelve_hour = false)
            .unwrap();
        assert!(!updated.clock.twelve_hour);
        assert!(!handle.settings().clock.twelve_hour);
        assert!(handle.take_dirty());
    }

    #[test]
    fn a_failed_save_is_reported_and_keeps_the_old_settings() {
        let dir = TempDir::new();
        let handle = SettingsHandle::open(&options(&dir));
        // A directory where the settings file belongs makes the next save fail.
        std::fs::create_dir_all(dir.0.join(SETTINGS_FILE)).unwrap();
        let error = handle
            .update(|settings| settings.updates.auto_check = false)
            .unwrap_err();
        assert!(error.starts_with("Could not save settings:"));
        assert!(handle.settings().updates.auto_check);
        assert!(!handle.take_dirty());
    }

    #[test]
    fn apply_ui_copies_about_and_update_values() {
        let ui = test_ui();
        let mut data = data(None);
        data.storage_status = "Settings saved.".to_owned();
        data.reset_confirm = true;
        data.settings.updates.auto_check = false;
        apply_ui(&ui, &data);
        assert_eq!(ui.get_settings_app_version().as_str(), APP_VERSION);
        assert_eq!(ui.get_settings_licence_text().as_str(), LICENCE_SUMMARY);
        assert_eq!(ui.get_settings_slint_notice().as_str(), SLINT_NOTICE);
        assert_eq!(ui.get_settings_font_notice().as_str(), FONT_NOTICE);
        assert_eq!(ui.get_settings_update_status().as_str(), "Not checked yet");
        assert!(!ui.get_settings_auto_check());
        assert!(ui.get_settings_reset_confirm());
        assert_eq!(ui.get_settings_storage_status().as_str(), "Settings saved.");
        assert!(!ui.get_settings_busy());
    }

    #[test]
    fn complete_check_records_state_and_last_checked() {
        let dir = TempDir::new();
        let now: Timestamp = "2026-12-21T10:00:00Z".parse().unwrap();

        let mut up_to_date = data(Some(&dir));
        complete_check(
            &mut up_to_date,
            CheckResult::UpToDate {
                latest: "9.9.9".to_owned(),
            },
            now,
        );
        assert_eq!(
            up_to_date.settings.updates.last_checked.as_deref(),
            Some(now.to_string().as_str())
        );
        assert!(up_to_date.update.ui().status.contains("up to date"));

        let mut available = data(Some(&dir));
        complete_check(
            &mut available,
            CheckResult::Available {
                version: "9.9.9".to_owned(),
                notes: String::new(),
                artifact: UpdateArtifact {
                    abi: "arm64-v8a".to_owned(),
                    url: "https://example.invalid/glance.apk".to_owned(),
                    sha256: "0".repeat(64),
                    size: 10,
                    signer_sha256: None,
                    signature: None,
                },
            },
            now,
        );
        assert!(available.update.pending().is_some());
        assert!(available.update.ui().can_download);
        assert!(available.settings.updates.last_checked.is_some());

        let mut no_artifact = data(Some(&dir));
        complete_check(
            &mut no_artifact,
            CheckResult::NoArtifact {
                latest: "9.9.9".to_owned(),
                abi: "x86_64".to_owned(),
            },
            now,
        );
        assert!(no_artifact.update.ui().status.contains("No update"));
        assert!(no_artifact.settings.updates.last_checked.is_some());

        let mut failed = data(Some(&dir));
        complete_check(
            &mut failed,
            CheckResult::Failed {
                message: "offline".to_owned(),
            },
            now,
        );
        assert!(failed.update.ui().status.contains("failed"));
        assert!(failed.settings.updates.last_checked.is_none());
    }

    #[test]
    fn mark_checked_reports_a_save_error() {
        let dir = TempDir::new();
        let mut data = data(Some(&dir));
        std::fs::create_dir_all(dir.0.join(SETTINGS_FILE)).unwrap();
        mark_checked(&mut data, Timestamp::now());
        assert!(data.storage_status.starts_with("Could not save settings:"));
    }

    #[test]
    fn attach_toggles_auto_check_and_resets_after_two_taps() {
        let dir = TempDir::new();
        let ui = test_ui();
        let handle = SettingsHandle::open(&options(&dir));
        attach(&ui, handle.clone());

        let initial = ui.get_settings_auto_check();
        ui.invoke_settings_toggle_auto_check();
        assert_eq!(ui.get_settings_auto_check(), !initial);
        assert!(handle.take_dirty());
        // Cities, Home and the clock are not part of the updates.
        let mut kept = handle
            .update(|settings| {
                settings.places = glance_core::settings::default_places();
                settings.home_place = settings.places[0].clone();
                settings.clock.twelve_hour = false;
            })
            .unwrap();

        ui.invoke_settings_reset_requested();
        assert!(ui.get_settings_reset_confirm());
        assert!(
            ui.get_settings_storage_status()
                .as_str()
                .contains("Nothing else changes")
        );
        ui.invoke_settings_reset_requested();
        assert!(!ui.get_settings_reset_confirm());
        assert_eq!(
            ui.get_settings_storage_status().as_str(),
            "Update settings reset."
        );
        assert!(ui.get_settings_auto_check());
        assert!(handle.take_dirty());
        kept.updates = UpdateSettings::default();
        assert_eq!(handle.settings(), kept);
        assert_eq!(SettingsHandle::open(&options(&dir)).settings(), kept);
    }

    #[test]
    fn a_poisoned_lock_still_returns_the_data() {
        let shared = Arc::new(Mutex::new(data(None)));
        let clone = Arc::clone(&shared);
        let _ = std::thread::spawn(move || {
            let _guard = clone.lock().unwrap();
            panic!("poison the lock");
        })
        .join();
        assert!(shared.is_poisoned());
        assert_eq!(lock_data(&shared).settings, AppSettings::default());
    }
}
