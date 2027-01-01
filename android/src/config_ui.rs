//! Config panel wiring: Home location, saved places, clock, theme and weather refresh.
//!
//! All edits go through [`SettingsHandle::update`], which saves atomically and marks the
//! runtime dirty so it reloads places, Home and clock options.

use std::sync::{Arc, Mutex, MutexGuard};

use glance_core::settings::{
    AppSettings, IdleSettings, LocationMode, RefreshSettings, SavedPlace, ThemeChoice,
};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::GlanceApp;
use crate::permissions::{self, Permission};
use crate::settings_ui::SettingsHandle;
use crate::ui::{SettingsPageRow, SettingsPlace};

#[derive(Default)]
struct ConfigState {
    results: Vec<SavedPlace>,
    search_status: String,
    location_message: String,
    busy: bool,
}

type Shared = Arc<Mutex<ConfigState>>;

fn lock(shared: &Shared) -> MutexGuard<'_, ConfigState> {
    shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn place_row(place: &SavedPlace, is_home: bool) -> SettingsPlace {
    let detail = if place.region.is_empty() {
        zone_label(&place.timezone)
    } else {
        format!("{} · {}", place.region, zone_label(&place.timezone))
    };
    SettingsPlace {
        id: SharedString::from(place.id.as_str()),
        name: SharedString::from(place.name.as_str()),
        detail: SharedString::from(detail),
        is_home,
    }
}

/// Display name for a dashboard page id.
fn page_name(id: &str) -> &'static str {
    match id {
        "library" => "Library",
        "home" => "Home",
        "world" => "World clock",
        "focus" => "Focus",
        "claude" => "AI Usages",
        "ship" => "Ship",
        "music" => "Music",
        "system" => "System",
        "shortcuts" => "Shortcuts",
        _ => "Calendar",
    }
}

/// Where a value stands in the choices of a setting, or -1.
fn chosen<T: PartialEq>(choices: &[T], value: &T) -> i32 {
    choices
        .iter()
        .position(|choice| choice == value)
        .and_then(|index| i32::try_from(index).ok())
        .unwrap_or(-1)
}

/// A time zone id for people to read: "Asia/Hong_Kong" becomes "Asia/Hong Kong".
fn zone_label(zone: &str) -> String {
    zone.replace('_', " ")
}

/// "3 of 4 allowed".
fn permission_summary() -> String {
    let snapshot = permissions::snapshot();
    let all = Permission::ALL;
    let allowed = all
        .into_iter()
        .filter(|permission| snapshot.status(*permission).is_granted())
        .count();
    if allowed == all.len() {
        "All allowed".to_owned()
    } else {
        format!("{allowed} of {} allowed", all.len())
    }
}

/// Copies settings and transient search state into the Config properties.
pub fn apply(ui: &GlanceApp, settings: &AppSettings) {
    apply_with(ui, settings, &ConfigState::default());
}

fn apply_with(ui: &GlanceApp, settings: &AppSettings, state: &ConfigState) {
    let home = settings.effective_home();
    ui.set_config_home_name(SharedString::from(home.name.as_str()));
    ui.set_config_home_detail(SharedString::from(
        if home.region.is_empty() {
            zone_label(&home.timezone)
        } else {
            format!("{} · {}", home.region, zone_label(&home.timezone))
        }
        .as_str(),
    ));
    ui.set_config_location_mode(SharedString::from(match settings.location_mode {
        LocationMode::Fixed => "fixed",
        LocationMode::Current => "current",
    }));
    ui.set_config_location_status(SharedString::from(permissions::snapshot().location.label()));
    ui.set_config_permission_summary(SharedString::from(permission_summary()));
    ui.set_config_location_message(SharedString::from(state.location_message.as_str()));
    ui.set_config_search_status(SharedString::from(state.search_status.as_str()));
    ui.set_config_busy(state.busy);
    ui.set_config_twelve_hour(settings.clock.twelve_hour);
    ui.set_config_nepali_digits(settings.clock.nepali_digits);
    ui.set_config_theme(chosen(&ThemeChoice::ALL, &settings.theme));
    // A value from the old one-minute steps shows as the next choice.
    let minutes = settings.refresh.effective_minutes();
    let shown = RefreshSettings::MINUTES
        .into_iter()
        .find(|choice| *choice >= minutes)
        .unwrap_or(RefreshSettings::MAX_MINUTES);
    ui.set_config_refresh_every(chosen(&RefreshSettings::MINUTES, &shown));
    ui.set_config_night_clock(settings.idle.night_clock);
    ui.set_config_lock_clock(settings.idle.lock_clock);
    ui.set_config_cycle_pages(settings.idle.cycle_pages);
    ui.set_config_follow_music(settings.idle.follow_music);
    ui.set_config_cycle_every(chosen(
        &IdleSettings::SECONDS,
        &settings.idle.effective_seconds(),
    ));
    let pinned = settings.idle.pinned(&settings.pages);
    ui.set_config_stay_on(pinned.unwrap_or_default().into());
    ui.set_config_stay_on_name(pinned.map_or("Off", page_name).into());
    let places: Vec<SettingsPlace> = settings
        .places
        .iter()
        .map(|place| place_row(place, place.id == settings.home_place.id))
        .collect();
    ui.set_config_places(ModelRc::new(VecModel::from(places)));
    let results: Vec<SettingsPlace> = state
        .results
        .iter()
        .map(|place| place_row(place, false))
        .collect();
    ui.set_config_results(ModelRc::new(VecModel::from(results)));
    let pages: Vec<SettingsPageRow> = glance_core::settings::PAGE_IDS
        .iter()
        .map(|id| SettingsPageRow {
            id: SharedString::from(*id),
            name: SharedString::from(page_name(id)),
            shown: !settings.pages.is_hidden(id),
            art: !settings.pages.is_plain(id),
            can_hide: *id != "home",
        })
        .collect();
    let shown = pages.iter().filter(|page| page.shown).count();
    ui.set_config_pages_shown(i32::try_from(shown).unwrap_or_default());
    ui.set_config_pages(ModelRc::new(VecModel::from(pages)));
}

fn refresh(ui: &GlanceApp, handle: &SettingsHandle, shared: &Shared) {
    apply_with(ui, &handle.settings(), &lock(shared));
}

fn edit(
    ui: &GlanceApp,
    handle: &SettingsHandle,
    shared: &Shared,
    change: impl FnOnce(&mut AppSettings),
) {
    if let Err(message) = handle.update(change) {
        lock(shared).location_message = message;
    }
    refresh(ui, handle, shared);
}

/// Wires every `config-*` callback of the Settings page.
pub fn attach(ui: &GlanceApp, handle: SettingsHandle) {
    let shared: Shared = Arc::new(Mutex::new(ConfigState::default()));
    refresh(ui, &handle, &shared);

    macro_rules! simple {
        ($on:ident, $change:expr) => {{
            let weak = ui.as_weak();
            let handle = handle.clone();
            let shared = Arc::clone(&shared);
            ui.$on(move || {
                if let Some(ui) = weak.upgrade() {
                    edit(&ui, &handle, &shared, $change);
                }
            });
        }};
    }
    macro_rules! indexed {
        ($on:ident, $change:expr) => {{
            let weak = ui.as_weak();
            let handle = handle.clone();
            let shared = Arc::clone(&shared);
            ui.$on(move |index| {
                let Ok(index) = usize::try_from(index) else {
                    return;
                };
                if let Some(ui) = weak.upgrade() {
                    #[allow(clippy::redundant_closure_call)]
                    edit(&ui, &handle, &shared, |settings| ($change)(settings, index));
                }
            });
        }};
    }

    simple!(on_config_toggle_clock, |settings| {
        settings.clock.twelve_hour = !settings.clock.twelve_hour;
    });
    simple!(on_config_toggle_nepali, |settings| {
        settings.clock.nepali_digits = !settings.clock.nepali_digits;
    });
    indexed!(on_config_pick_theme, |settings: &mut AppSettings, index| {
        if let Some(theme) = ThemeChoice::ALL.get::<usize>(index) {
            settings.theme = *theme;
        }
    });
    indexed!(
        on_config_pick_refresh,
        |settings: &mut AppSettings, index| {
            if let Some(minutes) = RefreshSettings::MINUTES.get::<usize>(index) {
                settings.refresh.interval_minutes = *minutes;
            }
        }
    );
    indexed!(on_config_pick_cycle, |settings: &mut AppSettings, index| {
        if let Some(seconds) = IdleSettings::SECONDS.get::<usize>(index) {
            settings.idle.cycle_seconds = *seconds;
        }
    });
    simple!(on_config_toggle_night, |settings| {
        settings.idle.night_clock = !settings.idle.night_clock;
    });
    simple!(on_config_toggle_lock_clock, |settings| {
        settings.idle.lock_clock = !settings.idle.lock_clock;
    });
    simple!(on_config_toggle_cycle, |settings| {
        settings.idle.cycle_pages = !settings.idle.cycle_pages;
    });
    simple!(on_config_toggle_follow_music, |settings| {
        settings.idle.follow_music = !settings.idle.follow_music;
    });
    simple!(on_config_use_fixed, |settings| {
        settings.location_mode = LocationMode::Fixed;
    });
    indexed!(on_config_place_home, |settings: &mut AppSettings, index| {
        settings.set_home_from_place(index);
    });
    indexed!(on_config_place_up, |settings: &mut AppSettings, index| {
        settings.move_place(index, -1);
    });
    indexed!(
        on_config_place_delete,
        |settings: &mut AppSettings, index| {
            settings.delete_place(index);
        }
    );
    {
        let weak = ui.as_weak();
        let handle = handle.clone();
        let shared = Arc::clone(&shared);
        ui.on_config_toggle_page(move |id| {
            if let Some(ui) = weak.upgrade() {
                edit(&ui, &handle, &shared, |settings| {
                    settings.pages.toggle_hidden(id.as_str());
                });
            }
        });
    }
    {
        let weak = ui.as_weak();
        let handle = handle.clone();
        let shared = Arc::clone(&shared);
        ui.on_config_pick_stay(move |id| {
            if let Some(ui) = weak.upgrade() {
                edit(&ui, &handle, &shared, |settings| {
                    settings.idle.stay_on = id.to_string();
                });
            }
        });
    }
    {
        let weak = ui.as_weak();
        let handle = handle.clone();
        let shared = Arc::clone(&shared);
        ui.on_config_toggle_page_art(move |id| {
            if let Some(ui) = weak.upgrade() {
                edit(&ui, &handle, &shared, |settings| {
                    settings.pages.toggle_plain(id.as_str());
                });
            }
        });
    }

    {
        let weak = ui.as_weak();
        let handle = handle.clone();
        let shared = Arc::clone(&shared);
        ui.on_config_refresh_weather(move || {
            if let Some(ui) = weak.upgrade() {
                // A no-op edit marks settings dirty, which makes the runtime refetch weather.
                edit(&ui, &handle, &shared, |_| {});
                lock(&shared).location_message = "Refreshing weather…".to_owned();
                refresh(&ui, &handle, &shared);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let handle = handle.clone();
        let shared = Arc::clone(&shared);
        ui.on_config_use_current(move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            {
                let mut state = lock(&shared);
                state.busy = true;
                state.location_message = "Getting approximate location…".to_owned();
            }
            refresh(&ui, &handle, &shared);
            let weak = weak.clone();
            let handle = handle.clone();
            let shared = Arc::clone(&shared);
            crate::location_sync::fetch_point(true, move |result| {
                let _ = slint::invoke_from_event_loop(move || {
                    let Some(ui) = weak.upgrade() else {
                        return;
                    };
                    lock(&shared).busy = false;
                    match result {
                        Ok(point) => {
                            lock(&shared).location_message =
                                format!("Using approx. {}", point.detail());
                            edit(&ui, &handle, &shared, |settings| {
                                crate::location_sync::apply_point(settings, point, true);
                            });
                        }
                        Err(message) => {
                            crate::logs::record("weather", &message);
                            lock(&shared).location_message = message;
                            refresh(&ui, &handle, &shared);
                        }
                    }
                });
            });
        });
    }
    {
        let weak = ui.as_weak();
        let handle = handle.clone();
        let shared = Arc::clone(&shared);
        ui.on_config_search(move |query| {
            let query = query.trim().to_owned();
            let Some(ui) = weak.upgrade() else {
                return;
            };
            if query.chars().count() < 2 {
                lock(&shared).search_status = "Type at least two letters".to_owned();
                refresh(&ui, &handle, &shared);
                return;
            }
            {
                let mut state = lock(&shared);
                state.busy = true;
                state.search_status = format!("Searching for {query}…");
                state.results.clear();
            }
            refresh(&ui, &handle, &shared);
            let weak = weak.clone();
            let handle = handle.clone();
            let shared = Arc::clone(&shared);
            std::thread::spawn(move || {
                let outcome = glance_weather::search_places(&query);
                let _ = slint::invoke_from_event_loop(move || {
                    let Some(ui) = weak.upgrade() else {
                        return;
                    };
                    {
                        let mut state = lock(&shared);
                        state.busy = false;
                        match outcome {
                            Ok(found) if found.is_empty() => {
                                state.search_status = format!("No places match {query}");
                            }
                            Ok(found) => {
                                state.search_status = format!("{} found", found.len());
                                state.results = found
                                    .into_iter()
                                    .map(|place| {
                                        SavedPlace::new(
                                            place.id,
                                            place.name,
                                            place.region,
                                            place.timezone,
                                            place.latitude,
                                            place.longitude,
                                        )
                                    })
                                    .collect();
                            }
                            Err(error) => {
                                let message = format!("Search failed: {error}");
                                crate::logs::record("weather", &message);
                                state.search_status = message;
                            }
                        }
                    }
                    refresh(&ui, &handle, &shared);
                });
            });
        });
    }
    {
        let weak = ui.as_weak();
        let handle = handle.clone();
        let shared = Arc::clone(&shared);
        ui.on_config_add_result(move |index| {
            let Ok(index) = usize::try_from(index) else {
                return;
            };
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let place = {
                let mut state = lock(&shared);
                let Some(place) = state.results.get(index).cloned() else {
                    return;
                };
                // Closing the results shows the saved places again, with the new one.
                state.results.clear();
                state.search_status = format!("Added {}", place.name);
                place
            };
            edit(&ui, &handle, &shared, |settings| settings.add_place(place));
        });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use glance_core::settings::SETTINGS_FILE;
    use slint::Model;

    use crate::cli::Options;
    use crate::test_platform::test_ui;

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let path =
                std::env::temp_dir().join(format!("glance-config-test-{}-{n}", std::process::id()));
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

    fn place(id: &str, name: &str, region: &str, timezone: &str) -> SavedPlace {
        SavedPlace::new(id, name, region, timezone, 27.7, 85.3)
    }

    fn two_places() -> Vec<SavedPlace> {
        vec![
            place("a", "Kathmandu", "Bagmati", "Asia/Kathmandu"),
            place("b", "London", "England", "Europe/London"),
        ]
    }

    #[test]
    fn time_zones_are_shown_without_underscores() {
        let row = place_row(&place("h", "Hong Kong", "", "Asia/Hong_Kong"), false);
        assert_eq!(row.detail.as_str(), "Asia/Hong Kong");
        let row = place_row(
            &place("f", "Fairfax", "Virginia", "America/New_York"),
            false,
        );
        assert_eq!(row.detail.as_str(), "Virginia · America/New York");
    }

    #[test]
    fn place_rows_show_region_and_timezone_or_timezone_alone() {
        let row = place_row(&place("a", "Kathmandu", "Bagmati", "Asia/Kathmandu"), true);
        assert_eq!(row.name.as_str(), "Kathmandu");
        assert_eq!(row.detail.as_str(), "Bagmati \u{00b7} Asia/Kathmandu");
        assert!(row.is_home);
        let row = place_row(&place("b", "London", "", "Europe/London"), false);
        assert_eq!(row.detail.as_str(), "Europe/London");
        assert!(!row.is_home);
    }

    #[test]
    fn permission_summary_counts_what_is_allowed() {
        let summary = permission_summary();
        assert!(summary.ends_with("allowed"), "{summary}");
    }

    #[test]
    fn apply_copies_home_clock_theme_and_places() {
        let ui = test_ui();
        let mut settings = AppSettings::default();
        settings.places = two_places();
        settings.home_place = settings.places[0].clone();
        settings.clock.twelve_hour = false;
        settings.clock.nepali_digits = true;
        settings.location_mode = LocationMode::Current;
        apply(&ui, &settings);
        assert_eq!(ui.get_config_home_name().as_str(), "Kathmandu");
        assert!(
            ui.get_config_home_detail()
                .as_str()
                .contains("Asia/Kathmandu")
        );
        assert_eq!(ui.get_config_location_mode().as_str(), "current");
        assert!(!ui.get_config_twelve_hour());
        assert!(ui.get_config_nepali_digits());
        assert_eq!(ui.get_config_theme(), 0);
        assert_eq!(ui.get_config_refresh_every(), 1);
        let rows = ui.get_config_places();
        assert_eq!(rows.row_count(), 2);
        assert!(rows.row_data(0).unwrap().is_home);
        assert!(!rows.row_data(1).unwrap().is_home);
        assert_eq!(ui.get_config_results().row_count(), 0);
        assert_eq!(ui.get_config_search_status().as_str(), "");
        assert!(!ui.get_config_busy());
    }

    #[test]
    fn apply_with_shows_search_results_and_messages() {
        let ui = test_ui();
        let state = ConfigState {
            results: vec![place("c", "Pokhara", "Gandaki", "Asia/Kathmandu")],
            search_status: "1 found".to_owned(),
            location_message: "Refreshing weather.".to_owned(),
            busy: true,
        };
        apply_with(&ui, &AppSettings::default(), &state);
        assert_eq!(ui.get_config_search_status().as_str(), "1 found");
        assert_eq!(
            ui.get_config_location_message().as_str(),
            "Refreshing weather."
        );
        assert!(ui.get_config_busy());
        let results = ui.get_config_results();
        assert_eq!(results.row_count(), 1);
        assert_eq!(results.row_data(0).unwrap().name.as_str(), "Pokhara");
    }

    #[test]
    fn edit_persists_changes_and_reports_failures() {
        let dir = TempDir::new();
        let handle = SettingsHandle::open(&options(&dir));
        let shared: Shared = Arc::new(Mutex::new(ConfigState::default()));
        let ui = test_ui();
        edit(&ui, &handle, &shared, |settings| {
            settings.clock.twelve_hour = false;
        });
        assert!(!handle.settings().clock.twelve_hour);
        assert!(!ui.get_config_twelve_hour());

        // A directory where the settings file belongs makes the next save fail.
        std::fs::remove_file(dir.0.join(SETTINGS_FILE)).unwrap();
        std::fs::create_dir_all(dir.0.join(SETTINGS_FILE)).unwrap();
        edit(&ui, &handle, &shared, |settings| {
            settings.clock.nepali_digits = true;
        });
        assert!(
            ui.get_config_location_message()
                .as_str()
                .starts_with("Could not save settings:")
        );
        assert!(!handle.settings().clock.nepali_digits);
        assert_eq!(
            lock(&shared).location_message,
            ui.get_config_location_message().to_string()
        );
    }

    #[test]
    fn attach_wires_clock_theme_and_place_callbacks() {
        let dir = TempDir::new();
        let ui = test_ui();
        let handle = SettingsHandle::open(&options(&dir));
        handle
            .update(|settings| {
                settings.places = two_places();
                settings.home_place = settings.places[0].clone();
            })
            .unwrap();
        attach(&ui, handle.clone());

        let twelve = ui.get_config_twelve_hour();
        ui.invoke_config_toggle_clock();
        assert_eq!(ui.get_config_twelve_hour(), !twelve);
        assert_eq!(handle.settings().clock.twelve_hour, !twelve);

        let nepali = ui.get_config_nepali_digits();
        ui.invoke_config_toggle_nepali();
        assert_eq!(handle.settings().clock.nepali_digits, !nepali);

        ui.invoke_config_pick_theme(4);
        assert_eq!(handle.settings().theme, ThemeChoice::Night);
        assert_eq!(ui.get_config_theme(), 4);
        ui.invoke_config_pick_theme(9);
        assert_eq!(handle.settings().theme, ThemeChoice::Night);

        ui.invoke_config_pick_refresh(4);
        assert_eq!(handle.settings().refresh.interval_minutes, 30);
        assert_eq!(ui.get_config_refresh_every(), 4);

        ui.invoke_config_use_fixed();
        assert_eq!(handle.settings().location_mode, LocationMode::Fixed);

        ui.invoke_config_place_home(1);
        assert_eq!(handle.settings().home_place.id, "b");
        assert_eq!(ui.get_config_home_name().as_str(), "London");

        ui.invoke_config_place_up(1);
        assert_eq!(handle.settings().places[0].id, "b");
        ui.invoke_config_place_up(1);
        assert_eq!(handle.settings().places[0].id, "a");
        ui.invoke_config_place_delete(1);
        assert_eq!(handle.settings().places.len(), 1);
        assert_eq!(handle.settings().home_place.id, "a");

        ui.invoke_config_place_delete(99);
        assert_eq!(handle.settings().places.len(), 1);

        ui.invoke_config_refresh_weather();
        assert_eq!(
            ui.get_config_location_message().as_str(),
            "Refreshing weather\u{2026}"
        );

        let pages = ui.get_config_pages();
        assert_eq!(pages.row_count(), 10);
        assert_eq!(pages.row_data(1).unwrap().name.as_str(), "Music");
        assert_eq!(pages.row_data(7).unwrap().name.as_str(), "Library");
        assert_eq!(ui.get_config_stay_on_name().as_str(), "Off");
        ui.invoke_config_pick_stay("music".into());
        assert_eq!(ui.get_config_stay_on().as_str(), "music");
        assert_eq!(ui.get_config_stay_on_name().as_str(), "Music");
        ui.invoke_config_pick_stay("".into());
        assert_eq!(ui.get_config_stay_on_name().as_str(), "Off");
        ui.invoke_config_pick_cycle(2);
        assert_eq!(handle.settings().idle.cycle_seconds, 30);
        assert_eq!(ui.get_config_cycle_every(), 2);
        ui.invoke_config_toggle_night();
        assert!(!handle.settings().idle.night_clock);
        ui.invoke_config_toggle_cycle();
        assert!(!ui.get_config_cycle_pages());
        assert_eq!(pages.row_data(0).unwrap().name.as_str(), "Home");
        assert!(!pages.row_data(0).unwrap().can_hide);
        assert!(pages.row_data(1).unwrap().can_hide);
        assert!(pages.row_data(1).unwrap().shown);
        ui.invoke_config_toggle_page("world".into());
        assert!(handle.settings().pages.is_hidden("world"));
        // A hidden page keeps its place in the list.
        assert_eq!(ui.get_config_pages_shown(), 9);
        let world = ui.get_config_pages().row_data(3).unwrap();
        assert_eq!(world.id.as_str(), "world");
        assert!(!world.shown);
        ui.invoke_config_toggle_page("world".into());
        assert_eq!(ui.get_config_pages_shown(), 10);
        ui.invoke_config_toggle_page("home".into());
        assert!(!handle.settings().pages.is_hidden("home"));
        ui.invoke_config_toggle_page_art("ship".into());
        assert!(handle.settings().pages.is_plain("ship"));
        assert!(!ui.get_config_pages().row_data(5).unwrap().art);
    }

    #[test]
    fn search_needs_two_letters_and_adding_without_results_does_nothing() {
        let dir = TempDir::new();
        let ui = test_ui();
        let handle = SettingsHandle::open(&options(&dir));
        attach(&ui, handle);
        ui.invoke_config_search("a".into());
        assert_eq!(
            ui.get_config_search_status().as_str(),
            "Type at least two letters"
        );
        ui.invoke_config_add_result(0);
        assert_eq!(
            ui.get_config_search_status().as_str(),
            "Type at least two letters"
        );
    }

    #[test]
    fn a_poisoned_lock_still_returns_the_state() {
        let shared: Shared = Arc::new(Mutex::new(ConfigState::default()));
        let clone = Arc::clone(&shared);
        let _ = std::thread::spawn(move || {
            let _guard = clone.lock().unwrap();
            panic!("poison the lock");
        })
        .join();
        assert!(shared.is_poisoned());
        assert_eq!(lock(&shared).search_status, "");
    }
}
