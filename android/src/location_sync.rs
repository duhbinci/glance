//! Approximate current location: the first-launch permission pass and periodic refresh.
//!
//! Location is read after the user grants it on first launch and then every 30 minutes
//! while Home is in Current mode. Refreshes never prompt. Coordinates are rounded to one
//! decimal (about 11 km) before they are stored or used for any request.
//!
//! Everything here runs on the UI thread through one Slint timer. Permission and location
//! answers arrive on other threads, so they only set atomics or post to the event loop.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use glance_core::settings::{AppSettings, GeoPoint, LocationMode, default_home_place};
use slint::ComponentHandle;

use crate::GlanceApp;
use crate::cli::Options;
use crate::permissions;
use crate::settings_ui::SettingsHandle;

/// How often Current mode re-reads the location.
const REFRESH_INTERVAL: Duration = Duration::from_secs(30 * 60);
/// How long to wait before trying again after a failed read.
const RETRY_INTERVAL: Duration = Duration::from_secs(5 * 60);
/// How many seconds to keep retrying the first-launch pass when the activity is not ready.
const FIRST_LAUNCH_ATTEMPTS: u32 = 10;

/// Set when the first-launch pass saw location granted, and consumed by the timer.
static FIRST_GRANT: AtomicBool = AtomicBool::new(false);

/// True when a first grant should move Home to the current location.
///
/// Settings cannot tell a chosen place from the default, so a Home that still equals the
/// built-in default counts as not chosen. A different fixed place is left alone.
pub fn adopt_on_first_grant(settings: &AppSettings) -> bool {
    settings.location_mode == LocationMode::Current || settings.home_place == default_home_place()
}

/// Stores `point`, optionally switching to Current mode. Returns true when anything changed.
pub fn apply_point(settings: &mut AppSettings, point: GeoPoint, switch_to_current: bool) -> bool {
    let mut changed = settings.current_location != Some(point);
    settings.current_location = Some(point);
    if switch_to_current && settings.location_mode != LocationMode::Current {
        settings.location_mode = LocationMode::Current;
        changed = true;
    }
    changed
}

/// True when a refresh should start, given the time since the last attempt and its outcome.
pub fn refresh_due(since_last: Option<Duration>, last_failed: bool) -> bool {
    let wait = if last_failed {
        RETRY_INTERVAL
    } else {
        REFRESH_INTERVAL
    };
    since_last.is_none_or(|elapsed| elapsed >= wait)
}

/// Reads the approximate location and rounds it to one decimal.
///
/// With `prompt` the permission dialog may be shown; without it, a missing permission is
/// an error. `done` runs on a platform thread.
pub fn fetch_point(prompt: bool, done: impl FnOnce(Result<GeoPoint, String>) + Send + 'static) {
    if !prompt && !permissions::snapshot().location.is_granted() {
        done(Err("Location permission is not granted".to_owned()));
        return;
    }
    permissions::request_location(move |result| {
        done(result.map(|fix| GeoPoint::rounded(fix.latitude, fix.longitude)));
    });
}

/// Saves `point` when it differs from the stored one (or the mode must change).
/// Returns the new settings only when something was written.
pub fn store_point(
    handle: &SettingsHandle,
    point: GeoPoint,
    switch_to_current: bool,
) -> Option<Result<AppSettings, String>> {
    let mut probe = handle.settings();
    if !switch_to_current && probe.location_mode != LocationMode::Current {
        return None;
    }
    if !apply_point(&mut probe, point, switch_to_current) {
        return None;
    }
    Some(handle.update(|settings| {
        apply_point(settings, point, switch_to_current);
    }))
}

/// Keeps the location timer alive.
pub struct LocationSync {
    _timer: Option<slint::Timer>,
}

struct Tick {
    ticks: u32,
    first_launch_started: bool,
    last_attempt: Option<Instant>,
}

/// Starts the first-launch pass and the 30 minute refresh. Does nothing in preview,
/// snapshot or fixed-time mode, or off Android.
pub fn attach(ui: &GlanceApp, handle: SettingsHandle, options: &Options) -> LocationSync {
    if options.at.is_some() || cfg!(test) || !permissions::permissions_supported() {
        return LocationSync { _timer: None };
    }
    let weak = ui.as_weak();
    let inflight = Arc::new(AtomicBool::new(false));
    let failed = Arc::new(AtomicBool::new(false));
    let tick = Rc::new(RefCell::new(Tick {
        ticks: 0,
        first_launch_started: false,
        last_attempt: None,
    }));
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_secs(1),
        move || {
            let mut state = tick.borrow_mut();
            state.ticks = state.ticks.saturating_add(1);
            // The first tick is about a second after the UI is up, so the activity is ready.
            if !state.first_launch_started {
                if permissions::first_launch_done() || state.ticks > FIRST_LAUNCH_ATTEMPTS {
                    state.first_launch_started = true;
                } else {
                    permissions::start_first_launch(Arc::new(|snapshot| {
                        if snapshot.location.is_granted() {
                            FIRST_GRANT.store(true, Ordering::SeqCst);
                        }
                    }));
                    // Stay unstarted until the flag is persisted, so a not-ready activity retries.
                    state.first_launch_started = permissions::first_launch_done();
                }
            }
            if inflight.load(Ordering::SeqCst) {
                return;
            }
            let first_grant = FIRST_GRANT.swap(false, Ordering::SeqCst);
            let settings = handle.settings();
            let switch = if first_grant {
                if !adopt_on_first_grant(&settings) {
                    return;
                }
                true
            } else {
                if settings.location_mode != LocationMode::Current
                    || !refresh_due(
                        state.last_attempt.map(|at| at.elapsed()),
                        failed.load(Ordering::SeqCst),
                    )
                    || !permissions::snapshot().location.is_granted()
                {
                    return;
                }
                false
            };
            state.last_attempt = Some(Instant::now());
            inflight.store(true, Ordering::SeqCst);
            let weak = weak.clone();
            let handle = handle.clone();
            let inflight = Arc::clone(&inflight);
            let failed = Arc::clone(&failed);
            fetch_point(false, move |result| {
                failed.store(result.is_err(), Ordering::SeqCst);
                let posted = slint::invoke_from_event_loop({
                    let inflight = Arc::clone(&inflight);
                    move || {
                        inflight.store(false, Ordering::SeqCst);
                        match result {
                            Ok(point) => {
                                if let Some(Ok(updated)) = store_point(&handle, point, switch)
                                    && let Some(ui) = weak.upgrade()
                                {
                                    crate::config_ui::apply(&ui, &updated);
                                }
                            }
                            Err(message) => eprintln!("Glance: location refresh failed: {message}"),
                        }
                    }
                });
                if posted.is_err() {
                    inflight.store(false, Ordering::SeqCst);
                }
            });
        },
    );
    LocationSync {
        _timer: Some(timer),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use glance_core::settings::SavedPlace;

    fn moved() -> GeoPoint {
        GeoPoint::rounded(51.51, -0.13)
    }

    #[test]
    fn first_grant_adopts_only_the_default_home() {
        let mut settings = AppSettings::default();
        assert!(adopt_on_first_grant(&settings));
        settings.home_place = SavedPlace::new("x", "X", "", "UTC", 1.0, 2.0);
        assert!(!adopt_on_first_grant(&settings));
        settings.location_mode = LocationMode::Current;
        assert!(adopt_on_first_grant(&settings));
    }

    #[test]
    fn apply_point_reports_real_changes_only() {
        let mut settings = AppSettings::default();
        assert!(apply_point(&mut settings, moved(), true));
        assert_eq!(settings.location_mode, LocationMode::Current);
        assert_eq!(settings.current_location, Some(moved()));
        assert!(!apply_point(&mut settings, moved(), true));
        assert!(!apply_point(&mut settings, moved(), false));
        assert!(apply_point(
            &mut settings,
            GeoPoint::rounded(0.0, 0.0),
            false
        ));
    }

    #[test]
    fn nearby_fixes_round_to_the_same_point() {
        assert_eq!(
            GeoPoint::rounded(51.5101, -0.1304),
            GeoPoint::rounded(51.5399, -0.1401)
        );
        assert_ne!(GeoPoint::rounded(51.5, -0.1), GeoPoint::rounded(51.6, -0.1));
    }

    #[test]
    fn refresh_is_due_on_start_and_after_the_interval() {
        assert!(refresh_due(None, false));
        assert!(!refresh_due(Some(Duration::from_secs(60)), false));
        assert!(!refresh_due(Some(Duration::from_secs(29 * 60)), false));
        assert!(refresh_due(Some(Duration::from_secs(30 * 60)), false));
    }

    #[test]
    fn failed_reads_retry_sooner() {
        assert!(!refresh_due(Some(Duration::from_secs(60)), true));
        assert!(refresh_due(Some(Duration::from_secs(5 * 60)), true));
    }

    #[test]
    fn fetch_without_permission_does_not_prompt() {
        let result = Arc::new(std::sync::Mutex::new(None));
        let slot = Arc::clone(&result);
        fetch_point(false, move |outcome| *slot.lock().unwrap() = Some(outcome));
        assert!(result.lock().unwrap().as_ref().unwrap().is_err());
    }
}
