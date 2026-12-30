//! Android interface and desktop preview helpers for Glance.

pub mod accounts;
pub mod android_bridge;
pub mod calendar_cache;
pub mod calendar_page;
pub mod calendar_source;
pub mod cli;
pub mod coalesce;
pub mod config_ui;
pub mod custom_ui;
pub mod discovery;
pub mod focus;
pub mod helper_manager;
pub mod keys_ui;
pub mod launch_ui;
pub mod library;
pub mod location_sync;
pub mod logs;
pub mod logs_ui;
pub mod model;
pub mod night;
pub mod pages;
pub mod pairing_store;
pub mod permissions;
pub mod permissions_ui;
pub mod places;
pub mod platform;
pub mod provision_ui;
pub mod qr;
pub mod remote;
pub mod ridge;
pub mod runtime;
pub mod sample;
pub mod secret_jobs;
pub mod secret_store;
pub mod server_model;
pub mod server_ui;
pub mod settings_ui;
pub mod snapshot;
pub mod storage;
pub mod timer;
pub mod update;
pub mod usage_focus;
pub mod weather;
pub mod work;
pub mod world_dial;
pub mod world_page;
mod worst;

#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub mod ui {
    slint::include_modules!();
}

pub use ui::GlanceApp;

/// Page index used by the custom-pages screen.
pub const CUSTOM_PAGE_INDEX: i32 = 9;
/// Page index of the Library page.
pub const LIBRARY_PAGE_INDEX: i32 = 10;
/// Number of dashboard pages.
pub const PAGE_COUNT: usize = 11;

#[cfg(target_os = "android")]
use slint::ComponentHandle;

#[cfg(target_os = "android")]
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn android_main(app: slint::android::AndroidApp) {
    crate::android_bridge::warm_class_cache();
    if let Err(error) = slint::android::init(app) {
        eprintln!("Glance: failed to start Android backend: {error}");
        return;
    }
    match GlanceApp::new() {
        Ok(ui) => {
            let mut options = crate::cli::Options::default();
            options.data_dir = crate::storage::platform_data_dir();
            match runtime::attach(&ui, &options) {
                Ok(_runtime) => {
                    if let Err(error) = ui.run() {
                        eprintln!("Glance: {error}");
                    }
                }
                Err(error) => eprintln!("Glance: {error}"),
            }
        }
        Err(error) => eprintln!("Glance: {error}"),
    }
}

/// Headless Slint platform shared by unit tests that need a `GlanceApp`.
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub mod test_platform {
    use std::rc::Rc;

    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    use slint::platform::{Platform, PlatformError, WindowAdapter};

    use crate::GlanceApp;

    struct TestPlatform;

    impl Platform for TestPlatform {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
            Ok(MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer))
        }
    }

    /// Builds a headless `GlanceApp`, reusing this thread's platform when present.
    pub fn test_ui() -> GlanceApp {
        let _ = slint::platform::set_platform(Box::new(TestPlatform));
        GlanceApp::new().unwrap()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod platform_tests {
    #[test]
    fn manifest_supports_both_orientations_and_required_permissions() {
        let manifest = include_str!("../Cargo.toml");
        assert!(manifest.contains("orientation = \"unspecified\""));
        assert!(!manifest.contains("sensorLandscape"));
        for permission in [
            "android.permission.INTERNET",
            "android.permission.REQUEST_INSTALL_PACKAGES",
            "android.permission.ACCESS_NETWORK_STATE",
            "android.permission.ACCESS_COARSE_LOCATION",
            "android.permission.ACCESS_FINE_LOCATION",
            "android.permission.READ_CALENDAR",
            "android.permission.CAMERA",
            "android.permission.POST_NOTIFICATIONS",
            "android.permission.READ_EXTERNAL_STORAGE",
        ] {
            assert!(
                manifest.contains(permission),
                "missing permission {permission}"
            );
        }
        assert!(manifest.contains("name = \"android.hardware.camera\""));
        assert!(manifest.contains("required = false"));
        assert!(manifest.contains("\"aarch64-linux-android\""));
        assert!(manifest.contains("\"armv7-linux-androideabi\""));
        assert!(manifest.contains("min_sdk_version = 24"));
        assert!(manifest.contains("target_sdk_version = 36"));
    }
}
