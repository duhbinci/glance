//! Runtime wiring: applies core models to Slint properties and handles pointer gestures.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::TryRecvError;
use std::time::Duration;

use glance_core::Timestamp;
use glance_core::clock::{ClockError, ClockModel, ClockOptions, localize_digits};
use glance_core::focus::{FocusTimer, day_key};
use glance_core::world::{City, WorldError, WorldModel};
use glance_weather::CachedWeather;
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::GlanceApp;
use crate::cli::{Options, Page};
use crate::focus as focus_ui;
use crate::model::{clock_parts, home_view};
use crate::pages;
use crate::places::{self, Place};
use crate::sample;
use crate::timer::MinuteTimer;
use crate::weather::{self, WeatherUpdate};
use crate::world_page;

/// Errors while starting the runtime.
#[derive(Debug)]
pub enum RuntimeError {
    /// The clock model could not be built.
    Clock(ClockError),
    /// The world clock model could not be built.
    World(WorldError),
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Clock(error) => write!(formatter, "{error}"),
            Self::World(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for RuntimeError {}

impl From<ClockError> for RuntimeError {
    fn from(error: ClockError) -> Self {
        Self::Clock(error)
    }
}

impl From<WorldError> for RuntimeError {
    fn from(error: WorldError) -> Self {
        Self::World(error)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Decision {
    Pending,
    Horizontal,
    Ignored,
}

#[derive(Clone, Copy, Debug)]
enum Gesture {
    None,
    Compass {
        start_x: f32,
        start_rotation: f32,
        dragging: bool,
    },
    Swipe {
        start_x: f32,
        start_y: f32,
        start_position: f32,
        decision: Decision,
    },
}

struct AppState {
    fixed: bool,
    instant: Timestamp,
    world_options: ClockOptions,
    places: Vec<Place>,
    home_place: Place,
    cities: Vec<City>,
    offset_minutes: i32,
    page: Page,
    selected_city: Option<usize>,
    dial_rotation: f32,
    highlighted_dot: i32,
    gesture: Gesture,
    empty: bool,
    music_playing: bool,
    music_volume: f32,
    weather_cache: HashMap<String, CachedWeather>,
    weather_rx: Option<std::sync::mpsc::Receiver<WeatherUpdate>>,
    weather_path: Option<PathBuf>,
    weather_last_attempt: i64,
    focus: FocusTimer,
    focus_path: Option<PathBuf>,
    custom: crate::custom_ui::CustomState,
    calendar: crate::calendar_page::CalendarRuntime,
    theme_phase: Option<&'static str>,
}

/// Keeps the minute timer and shared state alive while the UI runs.
pub struct AppRuntime {
    _state: Rc<RefCell<AppState>>,
    _timer: Option<Rc<MinuteTimer>>,
    _ticker: Option<slint::Timer>,
    _accounts: crate::accounts::AccountRuntime,
    _server: Rc<crate::server_ui::ServerRuntime>,
    _settings: crate::settings_ui::SettingsHandle,
}

#[cfg(target_os = "android")]
fn open_app_drawer() {
    let Ok(vm) = jni::JavaVM::singleton() else {
        eprintln!("Glance: app drawer failed: Java VM not ready");
        return;
    };
    if let Err(error) = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        env.call_static_method(
            jni::jni_str!("dev/duhbinci/glance/GlanceActivity"),
            jni::jni_str!("openAppDrawer"),
            jni::jni_sig!("()V"),
            &[],
        )?;
        Ok(())
    }) {
        eprintln!("Glance: app drawer failed: {error}");
    }
}

#[cfg(target_os = "android")]
fn launch_app(package: &str, activity: &str) {
    let Ok(vm) = jni::JavaVM::singleton() else {
        eprintln!("Glance: launch app failed: Java VM not ready");
        return;
    };
    let result = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        let package = env.new_string(package)?;
        let activity = env.new_string(activity)?;
        env.call_static_method(
            jni::jni_str!("dev/duhbinci/glance/GlanceActivity"),
            jni::jni_str!("launchApp"),
            jni::jni_sig!("(Ljava/lang/String;Ljava/lang/String;)V"),
            &[
                jni::JValue::Object(&package),
                jni::JValue::Object(&activity),
            ],
        )?;
        Ok(())
    });
    if let Err(error) = result {
        eprintln!("Glance: launch app failed: {error}");
    }
}

#[cfg(not(target_os = "android"))]
fn open_app_drawer() {}

#[cfg(not(target_os = "android"))]
fn launch_app(package: &str, activity: &str) {
    let _ = (package, activity);
}

#[derive(Clone, Copy, Debug, Default)]
struct Geometry {
    dial_cx: f32,
    dial_cy: f32,
    dial_hit: f32,
    swipe_decide: f32,
    swipe_commit: f32,
    drag_threshold: f32,
    swipe_up_start: f32,
    page_width: f32,
    focus_ring_cx: f32,
    focus_ring_cy: f32,
    focus_ring_radius: f32,
    focus_reset_cx: f32,
    focus_reset_cy: f32,
    focus_reset_radius: f32,
    focus_play_cx: f32,
    focus_play_cy: f32,
    focus_play_radius: f32,
    focus_skip_cx: f32,
    focus_skip_cy: f32,
    focus_skip_radius: f32,
}

fn geometry(ui: &GlanceApp) -> Geometry {
    Geometry {
        dial_cx: ui.get_layout_dial_cx(),
        dial_cy: ui.get_layout_dial_cy(),
        dial_hit: ui.get_layout_dial_hit(),
        swipe_decide: ui.get_layout_swipe_decide(),
        swipe_commit: ui.get_layout_swipe_commit(),
        drag_threshold: ui.get_layout_drag_threshold(),
        swipe_up_start: ui.get_layout_swipe_up_start(),
        page_width: ui.get_layout_page_width(),
        focus_ring_cx: ui.get_layout_focus_ring_cx(),
        focus_ring_cy: ui.get_layout_focus_ring_cy(),
        focus_ring_radius: ui.get_layout_focus_ring_radius(),
        focus_reset_cx: ui.get_layout_focus_reset_cx(),
        focus_reset_cy: ui.get_layout_focus_reset_cy(),
        focus_reset_radius: ui.get_layout_focus_reset_radius(),
        focus_play_cx: ui.get_layout_focus_play_cx(),
        focus_play_cy: ui.get_layout_focus_play_cy(),
        focus_play_radius: ui.get_layout_focus_play_radius(),
        focus_skip_cx: ui.get_layout_focus_skip_cx(),
        focus_skip_cy: ui.get_layout_focus_skip_cy(),
        focus_skip_radius: ui.get_layout_focus_skip_radius(),
    }
}

fn page_index(page: Page) -> i32 {
    match page {
        Page::Home => 0,
        Page::World => 1,
        Page::Focus => 2,
        Page::Claude => 3,
        Page::Sessions => 4,
        Page::Ship => 5,
        Page::Music => 6,
        Page::System => 7,
        Page::Shortcuts => 8,
        Page::Settings => 9,
        Page::Calendar => 10,
        Page::Custom => crate::CUSTOM_PAGE_INDEX,
    }
}

fn next_page(page: Page) -> Option<Page> {
    match page {
        Page::Home => Some(Page::World),
        Page::World => Some(Page::Focus),
        Page::Focus => Some(Page::Claude),
        Page::Claude => Some(Page::Sessions),
        Page::Sessions => Some(Page::Ship),
        Page::Ship => Some(Page::Music),
        Page::Music => Some(Page::System),
        Page::System => Some(Page::Shortcuts),
        Page::Shortcuts => Some(Page::Settings),
        Page::Settings => Some(Page::Calendar),
        Page::Calendar => Some(Page::Custom),
        Page::Custom => None,
    }
}

fn previous_page(page: Page) -> Option<Page> {
    match page {
        Page::Home => None,
        Page::World => Some(Page::Home),
        Page::Focus => Some(Page::World),
        Page::Claude => Some(Page::Focus),
        Page::Sessions => Some(Page::Claude),
        Page::Ship => Some(Page::Sessions),
        Page::Music => Some(Page::Ship),
        Page::System => Some(Page::Music),
        Page::Shortcuts => Some(Page::System),
        Page::Settings => Some(Page::Shortcuts),
        Page::Calendar => Some(Page::Settings),
        Page::Custom => Some(Page::Calendar),
    }
}

fn swipe_target(page: Page, dx: f32, commit: f32) -> Option<Page> {
    if dx <= -commit {
        next_page(page)
    } else if dx >= commit {
        previous_page(page)
    } else {
        None
    }
}

fn distance_squared(x: f32, y: f32, cx: f32, cy: f32) -> f32 {
    let dx = x - cx;
    let dy = y - cy;
    dx * dx + dy * dy
}

fn drag_page_position(start_position: f32, dx: f32, page_width: f32) -> f32 {
    if page_width <= 0.0 {
        return start_position;
    }
    let raw = start_position - dx / page_width;
    let last = crate::CUSTOM_PAGE_INDEX as f32;
    if raw < 0.0 {
        raw * 0.2
    } else if raw > last {
        last + (raw - last) * 0.2
    } else {
        raw
    }
}

fn set_page_now(ui: &GlanceApp, state: &mut AppState, page: Page) {
    state.page = page;
    let index = page_index(page);
    state.highlighted_dot = index;
    ui.set_page_dragging(true);
    ui.set_page_position(index as f32);
    ui.set_page_dragging(false);
    ui.set_page_index(index);
    ui.set_highlighted_dot(index);
}

fn shown_world_instant(state: &AppState) -> Timestamp {
    let shift = i64::from(state.offset_minutes) * 60;
    Timestamp::from_second(state.instant.as_second().saturating_add(shift)).unwrap_or(state.instant)
}

fn world_model(state: &AppState) -> Result<WorldModel, WorldError> {
    WorldModel::from_instant(
        state.instant,
        &state.home_place.zone,
        &state.cities,
        state.world_options,
        state.offset_minutes,
    )
}

fn home_clock(state: &AppState) -> Result<ClockModel, ClockError> {
    ClockModel::from_instant(state.instant, &state.home_place.zone, state.world_options)
}

fn world_clock(state: &AppState) -> Result<ClockModel, ClockError> {
    let instant = shown_world_instant(state);
    let zone = state
        .selected_city
        .and_then(|index| state.cities.get(index))
        .map_or(state.home_place.zone.as_str(), |city| city.zone.as_str());
    ClockModel::from_instant(instant, zone, state.world_options)
}

fn hub_time(state: &AppState) -> Result<String, ClockError> {
    let home = ClockModel::from_instant(
        shown_world_instant(state),
        &state.home_place.zone,
        state.world_options,
    )?;
    let parts = clock_parts(&home);
    Ok(format!("{}:{}", parts.hh, parts.mm))
}

fn now_instant(state: &AppState) -> Timestamp {
    if state.fixed {
        state.instant
    } else {
        Timestamp::now()
    }
}

fn now_ms(state: &AppState) -> i64 {
    now_instant(state).as_millisecond()
}

fn now_secs(state: &AppState) -> i64 {
    now_instant(state).as_second()
}

fn all_weather_places(places: &[Place], home: &Place) -> Vec<Place> {
    let mut all = places.to_vec();
    if !all.iter().any(|place| place.id == home.id) {
        all.push(home.clone());
    }
    all
}

fn localize_temperature(value: i32, nepali: bool) -> String {
    format!("{}°", localize_digits(&value.to_string(), nepali))
}

/// Reloads Home, saved places, clock options and theme after a Config edit.
fn apply_settings(state: &mut AppState, settings: &glance_core::settings::AppSettings) {
    state.home_place = places::home_place_from_saved(&settings.effective_home());
    let saved: Vec<Place> = settings.places.iter().map(places::from_saved).collect();
    if !saved.is_empty() {
        state.places = saved;
    }
    state.cities = state.places.iter().map(Place::city).collect();
    if state
        .selected_city
        .is_some_and(|index| index >= state.places.len())
    {
        state.selected_city = None;
    }
    state.world_options = ClockOptions {
        twelve_hour: settings.clock.twelve_hour,
        nepali_digits: settings.clock.nepali_digits,
    };
    state.theme_phase = settings.theme.phase();
}

fn refresh_all(ui: &GlanceApp, state: &AppState) {
    let now_seconds = now_secs(state);
    if let Ok(clock) = home_clock(state) {
        let view = home_view(&clock, sample::home_meta());
        ui.set_home_hh(view.hh);
        ui.set_home_mm(view.mm);
        ui.set_home_weekday(view.weekday);
        ui.set_home_day(view.day);
        ui.set_home_month_year(view.month_year);
        ui.set_home_np_day(view.np_day);
        ui.set_home_np_month_year(view.np_month_year);
        let home_weather =
            weather::display_for(&state.weather_cache, &state.home_place, now_seconds);
        let temp = home_weather
            .temperature
            .map_or_else(|| "–".to_owned(), |value| localize_temperature(value, true));
        let detail = if home_weather.missing {
            String::new()
        } else {
            let high = home_weather
                .high
                .map_or_else(|| "–".to_owned(), |value| localize_temperature(value, true));
            let low = home_weather
                .low
                .map_or_else(|| "–".to_owned(), |value| localize_temperature(value, true));
            let mut line = format!("H {high} · L {low}");
            if home_weather.stale {
                line.push_str(" · old");
            }
            line
        };
        ui.set_config_weather_status(slint::SharedString::from(if home_weather.missing {
            "No weather yet".to_owned()
        } else if home_weather.stale {
            format!("{temp} {} (old)", home_weather.cond)
        } else {
            format!("{temp} {}", home_weather.cond)
        }));
        ui.set_home_temp(slint::SharedString::from(temp));
        ui.set_home_cond(slint::SharedString::from(home_weather.cond));
        ui.set_home_mood(slint::SharedString::from(home_weather.mood));
        ui.set_home_detail(slint::SharedString::from(detail));
        ui.set_home_phase(slint::SharedString::from(
            state.theme_phase.unwrap_or(clock.phase.as_str()),
        ));
    }
    if let (Ok(world), Ok(clock), Ok(hub)) =
        (world_model(state), world_clock(state), hub_time(state))
    {
        let place = places::place_or_home(&state.places, &state.home_place, state.selected_city);
        let weather = weather::display_for(&state.weather_cache, &place, now_seconds);
        let view = world_page::world_view(
            &clock,
            &world,
            &state.places,
            &state.home_place,
            &weather,
            state.selected_city,
            state.dial_rotation,
            &hub,
        );
        ui.set_world_hh(view.hh);
        ui.set_world_mm(view.mm);
        ui.set_world_ampm(view.am_pm);
        ui.set_world_weekday(view.weekday);
        ui.set_world_day(view.day);
        ui.set_world_month(view.month);
        ui.set_world_city(view.city);
        ui.set_world_temp(view.temp);
        ui.set_world_cond(view.cond);
        ui.set_world_mood(view.mood);
        ui.set_world_region(view.region);
        ui.set_world_sun(view.sun);
        ui.set_world_hub_time(view.hub_time);
        ui.set_dial_labels(ModelRc::new(VecModel::from(view.labels)));
        ui.set_dial_rotation(view.rotation);
        ui.set_home_selected(view.home_selected);
        ui.set_world_phase(slint::SharedString::from(
            state.theme_phase.unwrap_or(clock.phase.as_str()),
        ));
        ui.set_world_scene(view.scene);
        ui.set_world_stale(view.stale);
        ui.set_world_missing(view.missing);
        ui.set_world_age(view.age);
    }
    let phase = state.theme_phase.map_or_else(
        || home_clock(state).map_or_else(|_| "day".to_owned(), |clock| clock.phase),
        str::to_owned,
    );
    let focus_view = focus_ui::focus_view(&state.focus, now_ms(state), &state.home_place.zone);
    ui.set_focus_time(focus_view.time);
    ui.set_focus_hint(focus_view.hint);
    ui.set_focus_mode(focus_view.mode);
    ui.set_focus_round(focus_view.round);
    ui.set_focus_total(focus_view.total);
    ui.set_focus_play(focus_view.play);
    ui.set_focus_progress(focus_view.progress);
    ui.set_focus_sessions(ModelRc::new(VecModel::from(focus_view.sessions)));
    ui.set_focus_phase(slint::SharedString::from(phase.as_str()));
    crate::work::apply_to_ui(ui, state.instant, &phase, state.empty);
    state.custom.refresh(ui);
    state.calendar.apply_to_ui(ui, now_instant(state));
    ui.set_page_index(page_index(state.page));
    ui.set_highlighted_dot(state.highlighted_dot);
}

fn rest_rotation(places: &[Place], selected: Option<usize>) -> f32 {
    match selected.and_then(|index| places.get(index)) {
        Some(place) => (-place.bearing).rem_euclid(360.0),
        None => 0.0,
    }
}

fn wrap_180(angle: f32) -> f32 {
    ((angle % 360.0) + 540.0) % 360.0 - 180.0
}

fn nearest_city(rotation: f32, places: &[Place], current: Option<usize>) -> Option<usize> {
    let mut best: Option<usize> = None;
    let mut best_distance = f32::MAX;
    for (index, place) in places.iter().enumerate() {
        let distance = wrap_180(place.bearing + rotation).abs();
        let better = distance < best_distance - 0.5
            || ((distance - best_distance).abs() <= 0.5 && current == Some(index));
        if better {
            best = Some(index);
            best_distance = distance.min(best_distance);
        }
    }
    best
}

fn select_city(ui: &GlanceApp, state: &mut AppState, selected: Option<usize>) {
    state.selected_city = selected;
    state.dial_rotation = rest_rotation(&state.places, selected);
    refresh_all(ui, state);
}

fn select_from_label(ui: &GlanceApp, state: &mut AppState, x: f32, y: f32, g: &Geometry) -> bool {
    let Ok(world) = world_model(state) else {
        return false;
    };
    let radius = g.dial_hit;
    if radius <= 0.0 {
        return false;
    }
    let dx = x - g.dial_cx;
    let dy = y - g.dial_cy;
    if (dx * dx + dy * dy).sqrt() <= radius * 0.233 {
        select_city(ui, state, None);
        return true;
    }
    let labels = world_page::dial_labels(
        &world,
        &state.places,
        state.dial_rotation,
        state.selected_city,
    );
    for label in labels.into_iter().rev() {
        let cx = label.x * radius;
        let cy = label.y * radius;
        if (dx - cx).abs() <= radius * 0.24 && (dy - cy).abs() <= radius * 0.19 {
            select_city(ui, state, Some(label.city_index.max(0) as usize));
            return true;
        }
    }
    false
}

fn default_places_for_preview(options: &Options) -> Vec<Place> {
    places::default_places()
        .into_iter()
        .take(options.city_count.max(1))
        .collect()
}

fn load_places_and_home(options: &Options) -> (Vec<Place>, Place) {
    let data_dir = options.data_dir.as_deref();
    let settings = data_dir.and_then(|directory| {
        glance_core::settings::SettingsStore::open(directory)
            .ok()
            .map(|store| store.settings().clone())
    });
    let home = settings
        .as_ref()
        .map(|settings| places::home_place_from_saved(&settings.effective_home()))
        .unwrap_or_else(places::home_place);
    if let Some(path) = options.places.as_deref() {
        match places::load_places(path) {
            Ok(places) => return (places, home),
            Err(error) => eprintln!("Glance: places file {} ignored: {error}", path.display()),
        }
    }
    if let Some(settings) = settings.as_ref() {
        let saved: Vec<Place> = settings.places.iter().map(places::from_saved).collect();
        if !saved.is_empty() {
            return (saved, home);
        }
    }
    if let Some(directory) = data_dir {
        let path = directory.join("places.txt");
        match places::load_places(&path) {
            Ok(places) => return (places, home),
            Err(places::PlaceError::Io(error)) if error.kind() == ErrorKind::NotFound => {
                let defaults = default_places_for_preview(options);
                if let Err(error) = places::save_places(&path, &defaults) {
                    eprintln!("Glance: could not save default places: {error}");
                }
                return (defaults, home);
            }
            Err(error) => eprintln!("Glance: saved places ignored: {error}"),
        }
    }
    (default_places_for_preview(options), home)
}

fn focus_today(state: &AppState) -> String {
    day_key(now_instant(state), &state.home_place.zone).unwrap_or_default()
}

fn inside_circle(x: f32, y: f32, cx: f32, cy: f32, radius: f32) -> bool {
    radius > 0.0 && distance_squared(x, y, cx, cy) <= radius * radius
}

fn handle_focus_tap(ui: &GlanceApp, state: &mut AppState, x: f32, y: f32, g: &Geometry) {
    let now = now_ms(state);
    let today = focus_today(state);
    let _ = state.focus.update(now, &today);
    let handled = if inside_circle(x, y, g.focus_play_cx, g.focus_play_cy, g.focus_play_radius) {
        state.focus.toggle(now);
        true
    } else if inside_circle(
        x,
        y,
        g.focus_reset_cx,
        g.focus_reset_cy,
        g.focus_reset_radius,
    ) {
        state.focus.reset();
        true
    } else if inside_circle(x, y, g.focus_skip_cx, g.focus_skip_cy, g.focus_skip_radius) {
        state.focus.skip(now);
        true
    } else if inside_circle(x, y, g.focus_ring_cx, g.focus_ring_cy, g.focus_ring_radius) {
        state.focus.toggle(now);
        true
    } else {
        false
    };
    if handled {
        focus_ui::save_timer(state.focus_path.as_deref(), &state.focus);
        refresh_all(ui, state);
    }
}

fn start_weather_fetch(state: &mut AppState, now_seconds: i64) {
    if state.weather_rx.is_some() {
        return;
    }
    state.weather_last_attempt = now_seconds;
    state.weather_rx = Some(weather::spawn_fetch(all_weather_places(
        &state.places,
        &state.home_place,
    )));
}

fn poll_weather(state: &mut AppState) -> bool {
    let mut updates = Vec::new();
    let mut finished = false;
    if let Some(receiver) = state.weather_rx.as_ref() {
        loop {
            match receiver.try_recv() {
                Ok(update) => updates.push(update),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    finished = true;
                    break;
                }
            }
        }
    }
    if finished {
        state.weather_rx = None;
    }
    let mut changed = false;
    for update in updates {
        if weather::apply_update(&mut state.weather_cache, update) {
            changed = true;
        }
    }
    if changed {
        weather::save_cache(state.weather_path.as_deref(), &state.weather_cache);
    }
    changed
}

/// Builds the initial state, applies it to the UI, wires callbacks and starts the minute timer.
pub fn attach(ui: &GlanceApp, options: &Options) -> Result<AppRuntime, RuntimeError> {
    let instant = options.at.unwrap_or_else(Timestamp::now);
    let home_options = ClockOptions {
        twelve_hour: true,
        nepali_digits: true,
    };
    let world_options = ClockOptions {
        twelve_hour: options.twelve_hour,
        nepali_digits: options.nepali_digits,
    };
    let (places, home_place) = load_places_and_home(options);
    let cities: Vec<City> = places.iter().map(Place::city).collect();
    ClockModel::from_instant(instant, &home_place.zone, home_options)?;
    WorldModel::from_instant(
        instant,
        &home_place.zone,
        &cities,
        world_options,
        options.offset_minutes,
    )?;

    ui.set_extra_inset_left(options.insets.left);
    ui.set_extra_inset_right(options.insets.right);
    ui.set_page_dragging(false);
    ui.set_page_position(page_index(options.page) as f32);
    ui.set_calendar_accounts_open(options.calendar_accounts);
    let accounts_runtime = crate::accounts::attach(ui, options);
    crate::permissions_ui::attach(ui);
    let settings_handle = crate::settings_ui::SettingsHandle::open(options);
    let server_runtime = Rc::new(crate::server_ui::ServerRuntime::start(options));
    server_runtime.bind_callbacks(ui);
    server_runtime.sync_to_ui(ui);

    let data_dir = options.data_dir.clone();
    let weather_path = data_dir
        .as_ref()
        .map(|directory| directory.join(weather::CACHE_FILE));
    let focus_path = data_dir
        .as_ref()
        .map(|directory| directory.join("focus.txt"));
    let weather_cache = weather::load_cache(weather_path.as_deref());
    let today = day_key(instant, &home_place.zone).unwrap_or_default();
    let mut focus = focus_ui::load_timer(focus_path.as_deref(), &today);
    let initial_focus = focus.update(instant.as_millisecond(), &today);
    let network_enabled = options.at.is_none() && !cfg!(test);
    let custom = crate::custom_ui::CustomState::load(options);
    let calendar = crate::calendar_page::CalendarRuntime::new(instant);

    let state = Rc::new(RefCell::new(AppState {
        fixed: options.at.is_some(),
        instant,
        world_options,
        places,
        home_place,
        cities,
        offset_minutes: options.offset_minutes,
        page: options.page,
        selected_city: None,
        dial_rotation: 0.0,
        highlighted_dot: page_index(options.page),
        gesture: Gesture::None,
        empty: options.empty,
        music_playing: false,
        music_volume: 0.0,
        weather_cache,
        weather_rx: None,
        weather_path,
        weather_last_attempt: 0,
        theme_phase: None,
        focus,
        focus_path,
        custom,
        calendar,
    }));

    if options.at.is_none() {
        let initial = settings_handle.settings();
        apply_settings(&mut state.borrow_mut(), &initial);
    }

    if initial_focus.day_changed || initial_focus.completed.is_some() {
        let state_ref = state.borrow();
        focus_ui::save_timer(state_ref.focus_path.as_deref(), &state_ref.focus);
    }
    if network_enabled {
        let now_seconds = instant.as_second();
        let needs_refresh = {
            let state_ref = state.borrow();
            weather::any_needs_refresh(
                &state_ref.weather_cache,
                &all_weather_places(&state_ref.places, &state_ref.home_place),
                now_seconds,
            )
        };
        if needs_refresh {
            start_weather_fetch(&mut state.borrow_mut(), now_seconds);
        }
    }

    pages::apply_to_ui(ui, options.empty, false, 0.0);
    crate::settings_ui::attach(ui, settings_handle.clone());
    crate::config_ui::attach(ui, settings_handle.clone());
    {
        let state_ref = state.borrow();
        refresh_all(ui, &state_ref);
    }

    let weak = ui.as_weak();
    {
        let state = state.clone();
        let weak = weak.clone();
        ui.on_pointer_down(move |x, y| {
            if let Some(ui) = weak.upgrade()
                && !ui.get_calendar_accounts_open()
                && !ui.get_server_open()
                && !ui.get_pairing_open()
                && !ui.get_permissions_open()
                && let Ok(mut state_ref) = state.try_borrow_mut()
            {
                handle_down(&ui, &mut state_ref, x, y);
            }
        });
    }
    {
        let state = state.clone();
        let weak = weak.clone();
        ui.on_pointer_move(move |x, y| {
            if let Some(ui) = weak.upgrade()
                && !ui.get_calendar_accounts_open()
                && !ui.get_server_open()
                && !ui.get_pairing_open()
                && !ui.get_permissions_open()
                && let Ok(mut state_ref) = state.try_borrow_mut()
            {
                handle_move(&ui, &mut state_ref, x, y);
            }
        });
    }
    {
        let state = state.clone();
        let weak = weak.clone();
        ui.on_pointer_up(move |x, y| {
            if let Some(ui) = weak.upgrade()
                && !ui.get_calendar_accounts_open()
                && !ui.get_server_open()
                && !ui.get_pairing_open()
                && !ui.get_permissions_open()
                && let Ok(mut state_ref) = state.try_borrow_mut()
            {
                handle_up(&ui, &mut state_ref, x, y);
            }
        });
    }
    {
        let state = state.clone();
        let weak = weak.clone();
        ui.on_pointer_cancel(move || {
            if let Some(ui) = weak.upgrade()
                && let Ok(mut state_ref) = state.try_borrow_mut()
            {
                state_ref.gesture = Gesture::None;
                state_ref.highlighted_dot = page_index(state_ref.page);
                ui.set_highlighted_dot(state_ref.highlighted_dot);
                ui.set_page_dragging(false);
                ui.set_page_position(state_ref.highlighted_dot as f32);
            }
        });
    }
    ui.on_open_app_drawer(open_app_drawer);
    ui.on_launch_app(|package, activity| {
        launch_app(package.as_str(), activity.as_str());
    });
    {
        let state = state.clone();
        let weak = weak.clone();
        ui.on_settings_close(move || {
            if let Some(ui) = weak.upgrade()
                && let Ok(mut state_ref) = state.try_borrow_mut()
            {
                set_page_now(&ui, &mut state_ref, Page::Shortcuts);
                state_ref.gesture = Gesture::None;
                refresh_all(&ui, &state_ref);
            }
        });
    }
    {
        let state = state.clone();
        let weak = weak.clone();
        ui.on_calendar_request_permission(move || {
            if let Some(ui) = weak.upgrade()
                && let Ok(state_ref) = state.try_borrow_mut()
            {
                let now = now_instant(&state_ref);
                state_ref.calendar.request_permission(now);
                refresh_all(&ui, &state_ref);
            }
        });
    }
    ui.on_music_prev(|| {});
    ui.on_music_next(|| {});
    {
        let state = state.clone();
        let weak = weak.clone();
        ui.on_music_play(move || {
            if let Some(ui) = weak.upgrade()
                && let Ok(mut state_ref) = state.try_borrow_mut()
            {
                state_ref.music_playing = !state_ref.music_playing;
                ui.set_music_playing(state_ref.music_playing);
            }
        });
    }
    {
        let state = state.clone();
        let weak = weak.clone();
        ui.on_music_volume_down(move || {
            if let Some(ui) = weak.upgrade()
                && let Ok(mut state_ref) = state.try_borrow_mut()
            {
                state_ref.music_volume = pages::adjust_volume(state_ref.music_volume, -0.1);
                ui.set_music_volume(state_ref.music_volume);
            }
        });
    }
    {
        let state = state.clone();
        let weak = weak.clone();
        ui.on_music_volume_up(move || {
            if let Some(ui) = weak.upgrade()
                && let Ok(mut state_ref) = state.try_borrow_mut()
            {
                state_ref.music_volume = pages::adjust_volume(state_ref.music_volume, 0.1);
                ui.set_music_volume(state_ref.music_volume);
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_shortcut_action(move |id| {
            if let Some(ui) = weak.upgrade() {
                match id.as_str() {
                    "settings" => ui.set_calendar_accounts_open(true),
                    "server" => ui.set_server_open(true),
                    _ => {}
                }
            }
        });
    }
    {
        let state = state.clone();
        let weak = weak.clone();
        ui.on_custom_action(move |action, index, value| {
            if let Some(ui) = weak.upgrade()
                && let Ok(mut state_ref) = state.try_borrow_mut()
            {
                if action.as_str() == "go-home" {
                    set_page_now(&ui, &mut state_ref, Page::Home);
                    state_ref.gesture = Gesture::None;
                } else {
                    state_ref
                        .custom
                        .handle_action(action.as_str(), index, value.as_str());
                }
                refresh_all(&ui, &state_ref);
            }
        });
    }
    {
        let state = state.clone();
        let weak = weak.clone();
        ui.on_custom_field(move |field, value| {
            if let Some(ui) = weak.upgrade()
                && let Ok(mut state_ref) = state.try_borrow_mut()
            {
                state_ref
                    .custom
                    .handle_field(field.as_str(), value.as_str());
                refresh_all(&ui, &state_ref);
            }
        });
    }
    {
        let state = state.clone();
        let weak = weak.clone();
        ui.on_custom_editing_changed(move |editing| {
            if let Some(ui) = weak.upgrade()
                && let Ok(mut state_ref) = state.try_borrow_mut()
            {
                state_ref.custom.set_editing(editing);
                refresh_all(&ui, &state_ref);
            }
        });
    }
    {
        let state = state.clone();
        let weak = weak.clone();
        ui.on_viewport_changed(move || {
            if let Some(ui) = weak.upgrade()
                && let Ok(state_ref) = state.try_borrow()
            {
                state_ref.custom.refresh(&ui);
            }
        });
    }

    let timer = if options.at.is_none() {
        let state = state.clone();
        let weak = weak.clone();
        Some(MinuteTimer::start(move || {
            if let Some(ui) = weak.upgrade()
                && let Ok(mut state_ref) = state.try_borrow_mut()
                && !state_ref.fixed
            {
                state_ref.instant = Timestamp::now();
                refresh_all(&ui, &state_ref);
            }
        }))
    } else {
        None
    };

    let ticker = if options.at.is_none() {
        let state = state.clone();
        let server = server_runtime.clone();
        let settings_handle = settings_handle.clone();
        let weak = weak.clone();
        let timer = slint::Timer::default();
        timer.start(
            slint::TimerMode::Repeated,
            Duration::from_secs(1),
            move || {
                if let Some(ui) = weak.upgrade() {
                    server.sync_to_ui(&ui);
                    if settings_handle.take_dirty()
                        && let Ok(mut state_ref) = state.try_borrow_mut()
                    {
                        apply_settings(&mut state_ref, &settings_handle.settings());
                        let now_seconds = Timestamp::now().as_second();
                        start_weather_fetch(&mut state_ref, now_seconds);
                        refresh_all(&ui, &state_ref);
                    }
                }
                if let Some(ui) = weak.upgrade()
                    && let Ok(mut state_ref) = state.try_borrow_mut()
                    && !state_ref.fixed
                {
                    let now = Timestamp::now();
                    let now_millis = now.as_millisecond();
                    let now_seconds = now.as_second();
                    let today = day_key(now, &state_ref.home_place.zone).unwrap_or_default();
                    let focus_update = state_ref.focus.update(now_millis, &today);
                    let focus_changed =
                        focus_update.day_changed || focus_update.completed.is_some();
                    let weather_changed = poll_weather(&mut state_ref);
                    if network_enabled
                        && state_ref.weather_rx.is_none()
                        && now_seconds.saturating_sub(state_ref.weather_last_attempt)
                            >= weather::RETRY_SECONDS
                    {
                        let places = all_weather_places(&state_ref.places, &state_ref.home_place);
                        if weather::any_needs_refresh(
                            &state_ref.weather_cache,
                            &places,
                            now_seconds,
                        ) {
                            start_weather_fetch(&mut state_ref, now_seconds);
                        }
                    }
                    if focus_changed {
                        focus_ui::save_timer(state_ref.focus_path.as_deref(), &state_ref.focus);
                    }
                    let running = state_ref.focus.is_running();
                    let calendar_active = state_ref.page == Page::Calendar
                        || ui.get_calendar_accounts_open()
                        || state_ref.page == Page::Home;
                    let calendar_changed = state_ref.calendar.poll(now, calendar_active);
                    if focus_changed || running || weather_changed || calendar_changed {
                        refresh_all(&ui, &state_ref);
                    }
                }
            },
        );
        Some(timer)
    } else {
        None
    };

    Ok(AppRuntime {
        _state: state,
        _timer: timer,
        _ticker: ticker,
        _accounts: accounts_runtime,
        _server: server_runtime,
        _settings: settings_handle,
    })
}

fn handle_down(ui: &GlanceApp, state: &mut AppState, x: f32, y: f32) {
    let g = geometry(ui);
    state.gesture = Gesture::None;
    state.highlighted_dot = page_index(state.page);
    ui.set_highlighted_dot(state.highlighted_dot);
    ui.set_page_dragging(false);

    if state.page == Page::World
        && distance_squared(x, y, g.dial_cx, g.dial_cy) <= g.dial_hit * g.dial_hit
    {
        state.gesture = Gesture::Compass {
            start_x: x,
            start_rotation: state.dial_rotation,
            dragging: false,
        };
    } else {
        state.gesture = Gesture::Swipe {
            start_x: x,
            start_y: y,
            start_position: ui.get_page_position(),
            decision: Decision::Pending,
        };
    }
}

fn handle_move(ui: &GlanceApp, state: &mut AppState, x: f32, y: f32) {
    let g = geometry(ui);
    match state.gesture {
        Gesture::None => {}
        Gesture::Compass {
            start_x,
            start_rotation,
            mut dragging,
        } => {
            let dx = x - start_x;
            if !dragging {
                if dx.abs() < g.drag_threshold {
                    return;
                }
                dragging = true;
            }
            let radius = g.dial_hit.max(1.0);
            let rotation = start_rotation + dx / radius * 180.0 / std::f32::consts::PI * 1.4;
            let rotation = rotation.rem_euclid(360.0);
            if (rotation - state.dial_rotation).abs() > f32::EPSILON {
                state.dial_rotation = rotation;
                let nearest = nearest_city(rotation, &state.places, state.selected_city);
                if nearest.is_some() {
                    state.selected_city = nearest;
                }
                refresh_all(ui, state);
            }
            state.gesture = Gesture::Compass {
                start_x,
                start_rotation,
                dragging,
            };
        }
        Gesture::Swipe {
            start_x,
            start_y,
            start_position,
            mut decision,
        } => {
            let dx = x - start_x;
            let dy = y - start_y;
            if decision == Decision::Pending {
                if dx.abs() < g.swipe_decide && dy.abs() < g.swipe_decide {
                    return;
                }
                decision = if dx.abs() > 1.5 * dy.abs() {
                    Decision::Horizontal
                } else {
                    Decision::Ignored
                };
            }
            if decision == Decision::Horizontal {
                ui.set_page_dragging(true);
                let position = drag_page_position(start_position, dx, g.page_width);
                if (position - ui.get_page_position()).abs() > f32::EPSILON {
                    ui.set_page_position(position);
                }
                let target = swipe_target(state.page, dx, g.swipe_commit);
                state.highlighted_dot = target.map_or(page_index(state.page), page_index);
                ui.set_highlighted_dot(state.highlighted_dot);
            }
            state.gesture = Gesture::Swipe {
                start_x,
                start_y,
                start_position,
                decision,
            };
        }
    }
}

fn handle_up(ui: &GlanceApp, state: &mut AppState, x: f32, y: f32) {
    handle_move(ui, state, x, y);
    let g = geometry(ui);
    match state.gesture {
        Gesture::None => {}
        Gesture::Compass {
            start_x,
            start_rotation,
            dragging,
        } => {
            let dx = x - start_x;
            state.gesture = Gesture::None;
            if dragging {
                let _ = start_rotation;
                let rotation =
                    nearest_city(state.dial_rotation, &state.places, state.selected_city)
                        .map(|index| rest_rotation(&state.places, Some(index)))
                        .unwrap_or(0.0);
                state.dial_rotation = rotation;
                refresh_all(ui, state);
            } else if dx.abs() < g.drag_threshold {
                select_from_label(ui, state, x, y, &g);
            }
        }
        Gesture::Swipe {
            start_x,
            start_y,
            start_position: _,
            decision,
        } => {
            let dx = x - start_x;
            let dy = y - start_y;
            if decision != Decision::Horizontal
                && start_y >= g.swipe_up_start
                && dy <= -g.swipe_commit
            {
                ui.invoke_open_app_drawer();
            }
            if state.page == Page::Focus
                && decision != Decision::Horizontal
                && dx.abs() <= g.swipe_decide
                && dy.abs() <= g.swipe_decide
            {
                handle_focus_tap(ui, state, x, y, &g);
            } else if decision == Decision::Horizontal {
                if let Some(page) = swipe_target(state.page, dx, g.swipe_commit) {
                    state.page = page;
                }
                let index = page_index(state.page);
                state.highlighted_dot = index;
                ui.set_page_index(index);
                ui.set_highlighted_dot(index);
                ui.set_page_dragging(false);
                ui.set_page_position(index as f32);
            } else {
                ui.set_page_dragging(false);
            }
            state.gesture = Gesture::None;
            state.highlighted_dot = page_index(state.page);
            refresh_all(ui, state);
        }
    }
    state.highlighted_dot = page_index(state.page);
    ui.set_highlighted_dot(state.highlighted_dot);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn page_index_matches_dot_order() {
        assert_eq!(page_index(Page::Home), 0);
        assert_eq!(page_index(Page::World), 1);
        assert_eq!(page_index(Page::Focus), 2);
        assert_eq!(page_index(Page::Claude), 3);
        assert_eq!(page_index(Page::Sessions), 4);
        assert_eq!(page_index(Page::Ship), 5);
        assert_eq!(page_index(Page::Music), 6);
        assert_eq!(page_index(Page::System), 7);
        assert_eq!(page_index(Page::Shortcuts), 8);
        assert_eq!(page_index(Page::Settings), 9);
        assert_eq!(page_index(Page::Calendar), 10);
    }

    #[test]
    fn drag_page_position_tracks_and_rubber_bands_at_ends() {
        assert!((drag_page_position(2.0, -400.0, 800.0) - 2.5).abs() < 1e-5);
        assert!((drag_page_position(0.0, 80.0, 800.0) - (-0.02)).abs() < 1e-5);
        let last = crate::CUSTOM_PAGE_INDEX as f32;
        assert!((drag_page_position(last, -80.0, 800.0) - (last + 0.02)).abs() < 1e-5);
        assert!((drag_page_position(1.0, 0.0, 0.0) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn wrap_180_keeps_shortest_angle() {
        assert_eq!(wrap_180(190.0), -170.0);
        assert_eq!(wrap_180(-190.0), 170.0);
        assert_eq!(wrap_180(360.0), 0.0);
    }

    #[test]
    fn nearest_city_finds_city_under_pointer() {
        let places = places::default_places();
        let selected = nearest_city(50.0, &places, Some(0));
        assert_eq!(selected, Some(0));
    }
}
