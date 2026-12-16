//! Android interface and desktop preview helpers for Glance.

pub mod cli;
pub mod model;
pub mod runtime;
pub mod sample;
pub mod snapshot;
pub mod timer;

#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub mod ui {
    slint::include_modules!();
}

pub use ui::GlanceApp;

#[cfg(target_os = "android")]
use slint::ComponentHandle;

#[cfg(target_os = "android")]
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn android_main(app: slint::android::AndroidApp) {
    if let Err(error) = slint::android::init(app) {
        eprintln!("Glance: failed to start Android backend: {error}");
        return;
    }
    match GlanceApp::new() {
        Ok(ui) => {
            let options = crate::cli::Options::default();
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
