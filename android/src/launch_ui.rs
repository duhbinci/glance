//! Launcher versus Home routing for the one Glance activity.
//!
//! Opened from the app icon (CATEGORY_LAUNCHER) Glance shows only the configuration
//! screen. Opened as the home app (CATEGORY_HOME, boot, Home button) it shows the
//! dashboard. The activity records launch, back and resume events and Rust polls them,
//! so an intent that arrives before the Slint UI is ready is not lost and a cold start
//! shows the right screen from the first frame. VIEW intents never change the screen.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use slint::ComponentHandle;

use crate::GlanceApp;
use crate::cli::Options;

/// Event bits returned by `GlanceActivity.takeEvents`.
pub const EVENT_LAUNCHER: i32 = 1;
/// The app was entered through the Home button or on boot.
pub const EVENT_HOME: i32 = 2;
/// The system Back button was pressed with nothing else to dismiss.
pub const EVENT_BACK: i32 = 4;
/// The activity resumed (default-home status may have changed).
pub const EVENT_RESUMED: i32 = 8;

/// How Glance was entered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    /// From the app icon: configuration only.
    Launcher,
    /// As the home app: the dashboard.
    Home,
}

/// Which entry, if any, is in a set of event bits. Home wins when both are set.
pub fn entry_from_events(events: i32) -> Option<Entry> {
    if events & EVENT_HOME != 0 {
        Some(Entry::Home)
    } else if events & EVENT_LAUNCHER != 0 {
        Some(Entry::Launcher)
    } else {
        None
    }
}

/// Whether the configuration screen is open after an entry. No entry (a VIEW intent,
/// recents, a permission dialog, a browser) changes nothing.
pub fn config_open_after(entry: Option<Entry>, current: bool) -> bool {
    match entry {
        Some(Entry::Launcher) => true,
        Some(Entry::Home) => false,
        None => current,
    }
}

/// What leaving the configuration screen does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leave {
    /// Show the dashboard.
    ShowDashboard,
    /// Move the task to the back; the dashboard belongs to the launcher.
    LeaveApp,
}

/// Decides what Done or Back does once no overlay is above the configuration screen.
pub fn leave_config(opened_from_launcher: bool, is_default_home: bool) -> Leave {
    if opened_from_launcher && !is_default_home {
        Leave::LeaveApp
    } else {
        Leave::ShowDashboard
    }
}

/// Overlays that sit above the dashboard or the configuration screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Overlays {
    /// The permissions card.
    pub permissions: bool,
    /// The logs overlay.
    pub logs: bool,
    /// The pairing overlay.
    pub pairing: bool,
    /// The server overlay.
    pub server: bool,
    /// The calendar accounts overlay.
    pub calendar_accounts: bool,
    /// The API keys overlay.
    pub keys: bool,
    /// The secret-provision confirmation screen.
    pub provision: bool,
    /// The question about restoring kept settings.
    pub restore: bool,
    /// The configuration screen itself.
    pub config: bool,
}

/// What the Back button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackAction {
    /// Nothing to dismiss; a home app stays put.
    Nothing,
    /// Close the permissions card.
    ClosePermissions,
    /// Close the logs overlay.
    CloseLogs,
    /// Close the pairing overlay.
    ClosePairing,
    /// Close the server overlay.
    CloseServer,
    /// Close the calendar accounts overlay.
    CloseCalendarAccounts,
    /// Close the API keys overlay.
    CloseKeys,
    /// Decline the secret-provision confirmation screen.
    CloseProvision,
    /// Put off the question about restoring kept settings.
    CloseRestore,
    /// Leave the configuration screen.
    LeaveConfig,
}

/// Overlays close first, topmost first, then the configuration screen.
pub fn back_action(overlays: Overlays) -> BackAction {
    if overlays.provision {
        BackAction::CloseProvision
    } else if overlays.restore {
        BackAction::CloseRestore
    } else if overlays.permissions {
        BackAction::ClosePermissions
    } else if overlays.logs {
        BackAction::CloseLogs
    } else if overlays.pairing {
        BackAction::ClosePairing
    } else if overlays.server {
        BackAction::CloseServer
    } else if overlays.calendar_accounts {
        BackAction::CloseCalendarAccounts
    } else if overlays.keys {
        BackAction::CloseKeys
    } else if overlays.config {
        BackAction::LeaveConfig
    } else {
        BackAction::Nothing
    }
}

/// Keeps the routing timer alive.
pub struct LaunchRuntime {
    _timer: Option<slint::Timer>,
}

/// True while any screen covers the dashboard.
pub fn overlay_open(ui: &GlanceApp) -> bool {
    overlays(ui) != Overlays::default()
}

fn overlays(ui: &GlanceApp) -> Overlays {
    Overlays {
        permissions: ui.get_permissions_open(),
        logs: ui.get_logs_open(),
        pairing: ui.get_pairing_open(),
        server: ui.get_server_open(),
        calendar_accounts: ui.get_calendar_accounts_open(),
        keys: ui.get_keys_open(),
        provision: ui.get_provision_open(),
        restore: ui.get_restore_open(),
        config: ui.get_config_open(),
    }
}

fn leave(ui: &GlanceApp, from_launcher: &Cell<bool>) {
    match leave_config(from_launcher.get(), platform::is_default_home()) {
        Leave::ShowDashboard => {
            ui.set_config_open(false);
            from_launcher.set(false);
        }
        Leave::LeaveApp => {
            // Keep the screen as it is; the task simply goes to the background.
            platform::leave_app();
        }
    }
}

/// Applies the entry that started the activity, wires Done and default-home, and polls
/// for later entries. Preview, snapshot and fixed-time runs skip the polling.
pub fn attach(ui: &GlanceApp, options: &Options) -> LaunchRuntime {
    let from_launcher = Rc::new(Cell::new(false));
    if options.page == crate::cli::Page::Settings {
        ui.set_config_open(true);
    }
    ui.set_is_default_home(platform::is_default_home());
    {
        let weak = ui.as_weak();
        let from_launcher = Rc::clone(&from_launcher);
        ui.on_config_close(move || {
            if let Some(ui) = weak.upgrade() {
                leave(&ui, &from_launcher);
            }
        });
    }
    ui.on_set_default_home(|| {
        if !platform::request_default_home() {
            eprintln!("Glance: could not open the default home app screen");
        }
    });
    if options.at.is_some() || !permissions_supported() {
        return LaunchRuntime { _timer: None };
    }
    let apply = {
        let weak = ui.as_weak();
        let from_launcher = Rc::clone(&from_launcher);
        move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let events = platform::take_events();
            if events & EVENT_RESUMED != 0 {
                ui.set_is_default_home(platform::is_default_home());
            }
            let entry = entry_from_events(events);
            let open = config_open_after(entry, ui.get_config_open());
            if open != ui.get_config_open() {
                ui.set_config_open(open);
            }
            match entry {
                Some(Entry::Launcher) => from_launcher.set(true),
                Some(Entry::Home) => from_launcher.set(false),
                None => {}
            }
            // Closed by the screen itself (Done is handled above): forget how it was opened.
            if !ui.get_config_open() {
                from_launcher.set(false);
            }
            if events & EVENT_BACK != 0 {
                match back_action(overlays(&ui)) {
                    BackAction::Nothing => {}
                    BackAction::ClosePermissions => ui.set_permissions_open(false),
                    BackAction::CloseLogs => ui.set_logs_open(false),
                    BackAction::ClosePairing => ui.set_pairing_open(false),
                    BackAction::CloseServer => ui.set_server_open(false),
                    BackAction::CloseCalendarAccounts => ui.set_calendar_accounts_open(false),
                    BackAction::CloseKeys => {
                        ui.set_keys_opencode_input("".into());
                        ui.set_keys_github_input("".into());
                        ui.set_keys_open(false);
                    }
                    BackAction::CloseProvision => ui.invoke_provision_decline(),
                    // Not an answer: the computer asks again when it next connects.
                    BackAction::CloseRestore => ui.set_restore_open(false),
                    BackAction::LeaveConfig => {
                        if !ui.invoke_config_back() {
                            leave(&ui, &from_launcher);
                        }
                    }
                }
            }
        }
    };
    // A cold start applies the launch before the first frame.
    apply();
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(200),
        apply,
    );
    LaunchRuntime {
        _timer: Some(timer),
    }
}

fn permissions_supported() -> bool {
    crate::permissions::permissions_supported()
}

#[cfg(target_os = "android")]
mod platform {
    fn call_bool(name: &jni::strings::JNIStr) -> bool {
        let Ok(vm) = jni::JavaVM::singleton() else {
            return false;
        };
        vm.attach_current_thread(|env| -> jni::errors::Result<bool> {
            let class = crate::android_bridge::activity_class_for(env)?;
            env.call_static_method(class, name, jni::jni_sig!("()Z"), &[])?
                .z()
        })
        .unwrap_or(false)
    }

    pub fn take_events() -> i32 {
        let Ok(vm) = jni::JavaVM::singleton() else {
            return 0;
        };
        vm.attach_current_thread(|env| -> jni::errors::Result<i32> {
            let class = crate::android_bridge::activity_class_for(env)?;
            env.call_static_method(
                class,
                jni::jni_str!("takeEvents"),
                jni::jni_sig!("()I"),
                &[],
            )?
            .i()
        })
        .unwrap_or(0)
    }

    pub fn is_default_home() -> bool {
        call_bool(jni::jni_str!("isDefaultHome"))
    }

    pub fn leave_app() -> bool {
        call_bool(jni::jni_str!("leaveApp"))
    }

    pub fn request_default_home() -> bool {
        call_bool(jni::jni_str!("requestDefaultHome"))
    }
}

#[cfg(not(target_os = "android"))]
mod platform {
    pub fn take_events() -> i32 {
        0
    }

    pub fn is_default_home() -> bool {
        false
    }

    pub fn leave_app() -> bool {
        false
    }

    pub fn request_default_home() -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_are_read_from_event_bits() {
        assert_eq!(entry_from_events(0), None);
        assert_eq!(entry_from_events(EVENT_BACK | EVENT_RESUMED), None);
        assert_eq!(entry_from_events(EVENT_LAUNCHER), Some(Entry::Launcher));
        assert_eq!(entry_from_events(EVENT_HOME), Some(Entry::Home));
        assert_eq!(
            entry_from_events(EVENT_HOME | EVENT_LAUNCHER),
            Some(Entry::Home)
        );
    }

    #[test]
    fn icon_opens_config_and_home_opens_dashboard() {
        assert!(config_open_after(Some(Entry::Launcher), false));
        assert!(!config_open_after(Some(Entry::Home), true));
    }

    #[test]
    fn other_intents_and_resumes_change_nothing() {
        assert!(config_open_after(None, true));
        assert!(!config_open_after(None, false));
    }

    #[test]
    fn leaving_config_depends_on_how_it_opened() {
        assert_eq!(leave_config(true, false), Leave::LeaveApp);
        assert_eq!(leave_config(true, true), Leave::ShowDashboard);
        assert_eq!(leave_config(false, false), Leave::ShowDashboard);
        assert_eq!(leave_config(false, true), Leave::ShowDashboard);
    }

    #[test]
    fn back_closes_overlays_before_the_config_screen() {
        let all = Overlays {
            permissions: true,
            logs: true,
            pairing: true,
            server: true,
            calendar_accounts: true,
            keys: true,
            provision: true,
            restore: false,
            config: true,
        };
        assert_eq!(back_action(all), BackAction::CloseProvision);
        let rest = Overlays {
            provision: false,
            ..all
        };
        assert_eq!(back_action(rest), BackAction::ClosePermissions);
        let rest = Overlays {
            permissions: false,
            ..rest
        };
        assert_eq!(back_action(rest), BackAction::CloseLogs);
        let rest = Overlays {
            logs: false,
            ..rest
        };
        assert_eq!(back_action(rest), BackAction::ClosePairing);
        let rest = Overlays {
            pairing: false,
            ..rest
        };
        assert_eq!(back_action(rest), BackAction::CloseServer);
        let rest = Overlays {
            server: false,
            ..rest
        };
        assert_eq!(back_action(rest), BackAction::CloseCalendarAccounts);
        let rest = Overlays {
            calendar_accounts: false,
            ..rest
        };
        assert_eq!(back_action(rest), BackAction::CloseKeys);
        let rest = Overlays {
            keys: false,
            ..rest
        };
        assert_eq!(back_action(rest), BackAction::LeaveConfig);
        let restore = Overlays {
            restore: true,
            ..Overlays::default()
        };
        assert_eq!(back_action(restore), BackAction::CloseRestore);
        assert_eq!(back_action(Overlays::default()), BackAction::Nothing);
    }

    #[test]
    fn attach_reads_overlays_and_wires_done_on_desktop() {
        let ui = crate::test_platform::test_ui();
        let runtime = attach(&ui, &Options::default());
        assert!(!ui.get_is_default_home());
        ui.set_config_open(true);
        ui.set_pairing_open(true);
        assert_eq!(back_action(overlays(&ui)), BackAction::ClosePairing);
        ui.set_pairing_open(false);
        ui.set_server_open(true);
        assert_eq!(back_action(overlays(&ui)), BackAction::CloseServer);
        ui.set_server_open(false);
        ui.set_calendar_accounts_open(true);
        assert_eq!(
            back_action(overlays(&ui)),
            BackAction::CloseCalendarAccounts
        );
        ui.set_calendar_accounts_open(false);
        ui.set_keys_open(true);
        assert_eq!(back_action(overlays(&ui)), BackAction::CloseKeys);
        ui.set_keys_open(false);
        ui.set_permissions_open(true);
        assert_eq!(back_action(overlays(&ui)), BackAction::ClosePermissions);
        ui.set_permissions_open(false);
        ui.set_logs_open(true);
        assert_eq!(back_action(overlays(&ui)), BackAction::CloseLogs);
        ui.set_logs_open(false);
        ui.set_provision_open(true);
        assert_eq!(back_action(overlays(&ui)), BackAction::CloseProvision);
        ui.set_provision_open(false);
        assert_eq!(back_action(overlays(&ui)), BackAction::LeaveConfig);

        // Done shows the dashboard: the desktop app is never the default home.
        ui.invoke_config_close();
        assert!(!ui.get_config_open());
        // Asking to become the default home app is unavailable on the desktop.
        ui.invoke_set_default_home();
        drop(runtime);
    }
}
