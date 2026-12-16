//! Settings and About page wiring: persistence, update buttons and background work.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use glance_core::Timestamp;
use glance_core::about::{APP_VERSION, FONT_NOTICE, LICENCE_SUMMARY, SLINT_NOTICE};
use glance_core::settings::{AppSettings, SettingsStore};
use slint::{ComponentHandle, SharedString, Weak};

use crate::GlanceApp;
use crate::cli::Options;
use crate::update::{
    CheckResult, PendingUpdate, SystemPlatform, UpdateController, UpdatePlatform, check_for_update,
    download_and_verify_update, install_downloaded_update,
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
                    storage_status = format!("Settings unavailable: {error}");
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
            data.storage_status = format!("Could not save settings: {error}");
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
        let _ = slint::invoke_from_event_loop(move || {
            let mut data = lock_data(&shared);
            complete_check(&mut data, result, Timestamp::now());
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
                    data.storage_status = format!("Could not save settings: {error}");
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
                data.storage_status = "Tap Reset again to clear settings.".to_owned();
                apply_ui(&ui, &data);
                return;
            }
            data.reset_confirm = false;
            let save_result = data.store.as_mut().map(|store| store.reset());
            match save_result {
                Some(Ok(())) | None => {
                    data.settings = AppSettings::default();
                    data.update = UpdateController::new();
                    data.storage_status = "Settings reset to defaults.".to_owned();
                    data.dirty = true;
                }
                Some(Err(error)) => {
                    data.storage_status = format!("Could not reset settings: {error}");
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
