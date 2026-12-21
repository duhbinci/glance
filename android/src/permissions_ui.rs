//! Permissions overlay wiring: status refresh and Android permission requests.
//!
//! The overlay shows one card per capability. Every request goes through
//! [`crate::permissions`], and the statuses are re-read from a snapshot after the
//! answer so the cards show Granted, Denied or Not asked.

use slint::{ComponentHandle, SharedString, Weak};

use crate::GlanceApp;
use crate::permissions::{self, Permission, PermissionSnapshot, PermissionStatus};

fn status_text(status: PermissionStatus) -> SharedString {
    SharedString::from(status.label())
}

fn apply(ui: &GlanceApp, snapshot: PermissionSnapshot) {
    ui.set_permissions_location_status(status_text(snapshot.location));
    ui.set_permissions_location_granted(snapshot.location.is_granted());
    ui.set_permissions_calendar_status(status_text(snapshot.calendar));
    ui.set_permissions_calendar_granted(snapshot.calendar.is_granted());
    ui.set_permissions_camera_status(status_text(snapshot.camera));
    ui.set_permissions_camera_granted(snapshot.camera.is_granted());
    ui.set_permissions_notifications_status(status_text(snapshot.notifications));
    ui.set_permissions_notifications_granted(snapshot.notifications.is_granted());
}

fn refresh(ui: &GlanceApp) {
    apply(ui, permissions::snapshot());
}

fn set_message(ui: &GlanceApp, message: impl Into<SharedString>) {
    ui.set_permissions_message(message.into());
}

fn finish(weak: Weak<GlanceApp>, message: String) {
    let _ = slint::invoke_from_event_loop(move || {
        let Some(ui) = weak.upgrade() else {
            return;
        };
        ui.set_permissions_busy(false);
        set_message(&ui, message);
        refresh(&ui);
    });
}

fn request(permission: Permission, weak: Weak<GlanceApp>) {
    if let Some(ui) = weak.upgrade() {
        ui.set_permissions_busy(true);
        set_message(&ui, format!("Requesting {}…", permission.label()));
    }
    permissions::request_permission(permission, move |outcome| {
        let message = format!("{}: {}", outcome.permission.label(), outcome.status.label());
        finish(weak, message);
    });
}

fn request_location(weak: Weak<GlanceApp>) {
    if let Some(ui) = weak.upgrade() {
        ui.set_permissions_busy(true);
        set_message(&ui, "Requesting location…");
    }
    permissions::request_location(move |result| {
        let message = match result {
            Ok(fix) => format!("Location: {fix}"),
            Err(message) => message,
        };
        finish(weak, message);
    });
}

/// Applies the current permission state and wires the overlay callbacks.
pub fn attach(ui: &GlanceApp) {
    refresh(ui);
    set_message(
        ui,
        if permissions::permissions_supported() {
            "Tap Allow to ask Android for a permission."
        } else {
            "Permission dialogs are available in the Android app."
        },
    );

    {
        let weak = ui.as_weak();
        ui.on_permissions_request_location(move || request_location(weak.clone()));
    }
    {
        let weak = ui.as_weak();
        ui.on_permissions_request_calendar(move || request(Permission::CalendarRead, weak.clone()));
    }
    {
        let weak = ui.as_weak();
        ui.on_permissions_request_camera(move || request(Permission::Camera, weak.clone()));
    }
    {
        let weak = ui.as_weak();
        ui.on_permissions_request_notifications(move || {
            request(Permission::Notifications, weak.clone());
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_permissions_open_settings(move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            if permissions::open_app_settings() {
                set_message(&ui, "Opened Android settings.");
            } else {
                set_message(&ui, "Android settings are only available in the app.");
            }
        });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn status_text_matches_the_ui_wording() {
        assert_eq!(status_text(PermissionStatus::Granted), "Granted");
        assert_eq!(status_text(PermissionStatus::Denied), "Denied");
        assert_eq!(status_text(PermissionStatus::Unknown), "Not asked");
        assert_eq!(status_text(PermissionStatus::NotRequired), "Not needed");
    }

    #[test]
    fn attach_refreshes_and_requests_on_desktop_without_dialogs() {
        let ui = crate::test_platform::test_ui();
        attach(&ui);
        assert_eq!(
            ui.get_permissions_message().as_str(),
            "Permission dialogs are available in the Android app."
        );
        assert!(!ui.get_permissions_busy());
        assert_eq!(
            ui.get_permissions_location_status().as_str(),
            permissions::snapshot().location.label()
        );

        ui.invoke_permissions_request_calendar();
        assert!(ui.get_permissions_busy());
        assert_eq!(
            ui.get_permissions_message().as_str(),
            "Requesting Calendar…"
        );

        ui.invoke_permissions_request_camera();
        assert_eq!(ui.get_permissions_message().as_str(), "Requesting Camera…");

        ui.invoke_permissions_request_notifications();
        assert_eq!(
            ui.get_permissions_message().as_str(),
            "Requesting Notifications…"
        );

        ui.invoke_permissions_request_location();
        assert_eq!(
            ui.get_permissions_message().as_str(),
            "Requesting location…"
        );

        ui.invoke_permissions_open_settings();
        assert_eq!(
            ui.get_permissions_message().as_str(),
            "Android settings are only available in the app."
        );
    }
}
