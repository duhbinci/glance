//! Keeps the settings on the paired computers, and asks before taking back what they kept.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use glance_core::settings::AppSettings;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use slint::{ComponentHandle, SharedString};

use crate::GlanceApp;
use crate::helper_manager::{ManagerHandle, RestoreOffer};
use crate::settings_ui::SettingsHandle;

const POLL_INTERVAL: Duration = Duration::from_secs(1);

/// Keeps the polling timer alive.
pub struct RestoreRuntime {
    _timer: slint::Timer,
}

struct Shared {
    manager: ManagerHandle,
    settings: SettingsHandle,
    /// What the helpers were last given, so that unchanged settings are not rendered again.
    sent: RefCell<Option<AppSettings>>,
    /// Offers not answered yet; the first one is on screen.
    offers: RefCell<Vec<RestoreOffer>>,
}

/// The settings after restoring an offer, or `None` when it would change nothing or cannot be
/// read by this version.
fn restored(current: &AppSettings, offer: &RestoreOffer) -> Option<AppSettings> {
    match current.with_backup(&offer.settings) {
        Ok(restored) => (restored != *current).then_some(restored),
        Err(error) => {
            crate::logs::record("settings", format!("Kept settings not usable: {error}"));
            None
        }
    }
}

fn saved_text(saved_at: u64, zone: &TimeZone) -> String {
    i64::try_from(saved_at)
        .ok()
        .and_then(|seconds| Timestamp::from_second(seconds).ok())
        .map_or_else(String::new, |time| {
            zone.to_datetime(time)
                .strftime("Last changed %-d %B %Y, %H:%M")
                .to_string()
        })
}

fn keep_current(shared: &Shared) {
    let settings = shared.settings.settings();
    if shared.sent.borrow().as_ref() == Some(&settings) {
        return;
    }
    match settings.to_backup() {
        Ok(backup) => shared.manager.set_backup(backup),
        Err(error) => crate::logs::record("settings", format!("Settings not kept: {error}")),
    }
    *shared.sent.borrow_mut() = Some(settings);
}

/// Shows the first offer that would change something; the others are answered right away.
fn show_next(ui: &GlanceApp, shared: &Shared) {
    let current = shared.settings.settings();
    let mut offers = shared.offers.borrow_mut();
    while let Some(offer) = offers.first() {
        if restored(&current, offer).is_some() {
            ui.set_restore_helper(SharedString::from(offer.helper_name.as_str()));
            ui.set_restore_saved(saved_text(offer.saved_at, &TimeZone::system()).into());
            ui.set_restore_open(true);
            return;
        }
        let _ = shared.manager.restore_answered(&offer.helper_id);
        offers.remove(0);
    }
    ui.set_restore_open(false);
}

fn poll(ui: &GlanceApp, shared: &Shared) {
    keep_current(shared);
    let new = shared.manager.take_restores();
    if new.is_empty() {
        return;
    }
    {
        let mut offers = shared.offers.borrow_mut();
        for offer in new {
            // Offered again after a reconnect.
            match offers
                .iter_mut()
                .find(|old| old.helper_id == offer.helper_id)
            {
                Some(old) => *old = offer,
                None => offers.push(offer),
            }
        }
    }
    show_next(ui, shared);
}

fn answer(ui: &GlanceApp, shared: &Shared, accept: bool) {
    let Some(offer) = shared.offers.borrow().first().cloned() else {
        ui.set_restore_open(false);
        return;
    };
    if accept && let Some(settings) = restored(&shared.settings.settings(), &offer) {
        // A failed save keeps the question open, and the kept settings with it.
        match shared.settings.update(|current| *current = settings) {
            Ok(settings) => {
                let _ = shared.manager.set_sources(settings.sources);
            }
            Err(_) => return,
        }
    }
    keep_current(shared);
    let _ = shared.manager.restore_answered(&offer.helper_id);
    shared.offers.borrow_mut().remove(0);
    show_next(ui, shared);
}

/// Wires the question to the helper manager. Without one (snapshots, tests) it never opens.
pub fn attach(
    ui: &GlanceApp,
    manager: Option<ManagerHandle>,
    settings: SettingsHandle,
) -> RestoreRuntime {
    let timer = slint::Timer::default();
    let Some(manager) = manager else {
        return RestoreRuntime { _timer: timer };
    };
    let shared = Rc::new(Shared {
        manager,
        settings,
        sent: RefCell::new(None),
        offers: RefCell::new(Vec::new()),
    });
    let bind = |accept: bool| {
        let (weak, shared) = (ui.as_weak(), Rc::clone(&shared));
        move || {
            if let Some(ui) = weak.upgrade() {
                answer(&ui, &shared, accept);
            }
        }
    };
    ui.on_restore_accept(bind(true));
    ui.on_restore_refuse(bind(false));
    let weak = ui.as_weak();
    timer.start(slint::TimerMode::Repeated, POLL_INTERVAL, move || {
        if let Some(ui) = weak.upgrade() {
            poll(&ui, &shared);
        }
    });
    RestoreRuntime { _timer: timer }
}

/// Fills the question for a snapshot.
pub fn preview(ui: &GlanceApp) {
    ui.set_restore_helper("Alex's PC".into());
    ui.set_restore_saved("Last changed 30 December 2026, 23:54".into());
    ui.set_restore_open(true);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn only_useful_offers_are_shown() {
        let current = AppSettings::default();
        let mut old = current.clone();
        let offer = |settings| RestoreOffer {
            helper_id: "h1".to_owned(),
            helper_name: "PC".to_owned(),
            saved_at: 0,
            settings,
        };
        assert_eq!(restored(&current, &offer(old.to_backup().unwrap())), None);
        assert_eq!(restored(&current, &offer(serde_json::json!({}))), None);
        old.clock.nepali_digits = true;
        assert_eq!(
            restored(&current, &offer(old.to_backup().unwrap())),
            Some(old)
        );
    }

    #[test]
    fn the_date_is_written_out() {
        assert_eq!(
            saved_text(1_798_675_800, &TimeZone::UTC),
            "Last changed 31 December 2026, 00:10"
        );
    }
}
