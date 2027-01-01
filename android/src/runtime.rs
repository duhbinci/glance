//! Runtime wiring: applies core models to Slint properties and handles pointer gestures.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

use glance_core::Timestamp;
use glance_core::clock::{ClockError, ClockModel, ClockOptions, localize_digits};
use glance_core::focus::{FocusTimer, day_key};
use glance_core::settings::Purpose;
use glance_weather::CachedWeather;
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::GlanceApp;
use crate::cli::{Options, Page};
use crate::focus as focus_ui;
use crate::model::home_view;
use crate::pages;
use crate::places::{self, Place};
use crate::sample;
use crate::timer::MinuteTimer;
use crate::weather::{self, WeatherUpdate};
use crate::world_dial::{DialError, DialGeometry, DialRender, DialSession, DialTrack};
use crate::world_page;

/// Errors while starting the runtime.
#[derive(Debug)]
pub enum RuntimeError {
    /// The clock model could not be built.
    Clock(ClockError),
    /// The world clock model could not be built.
    World(DialError),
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

impl From<DialError> for RuntimeError {
    fn from(error: DialError) -> Self {
        Self::World(error)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Decision {
    Pending,
    Horizontal,
    /// Up from the bottom edge, towards Home.
    Up,
    Ignored,
}

/// How fast the finger moves sideways, in logical pixels per millisecond.
#[derive(Clone, Copy, Debug)]
struct Speed {
    x: f32,
    at_ms: f64,
    value: f32,
}

impl Speed {
    /// A finger that has not moved for this long before lifting rests.
    const REST_MS: f64 = 50.0;

    fn new(x: f32, now_ms: f64) -> Self {
        Self {
            x,
            at_ms: now_ms,
            value: 0.0,
        }
    }

    fn moved(&mut self, x: f32, now_ms: f64) {
        let elapsed = now_ms - self.at_ms;
        // Events closer together than this would give wild figures.
        if (x - self.x).abs() < f32::EPSILON || elapsed < 4.0 {
            return;
        }
        let latest = (x - self.x) / elapsed as f32;
        self.value = if elapsed > Self::REST_MS {
            latest
        } else {
            0.7 * latest + 0.3 * self.value
        };
        self.x = x;
        self.at_ms = now_ms;
    }

    fn at_release(&self, now_ms: f64) -> f32 {
        if now_ms - self.at_ms > Self::REST_MS {
            0.0
        } else {
            self.value
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Gesture {
    None,
    Dial,
    Swipe {
        start_x: f32,
        start_y: f32,
        /// Finger and page where the page began to follow.
        grab_x: f32,
        grab_position: f32,
        speed: Speed,
        decision: Decision,
    },
}

struct AppState {
    fixed: bool,
    instant: Timestamp,
    started: Instant,
    world_options: ClockOptions,
    places: Vec<Place>,
    home_place: Place,
    page: Page,
    dial: DialSession,
    highlighted_dot: i32,
    gesture: Gesture,
    music_playing: bool,
    music_volume: f32,
    weather_cache: HashMap<String, CachedWeather>,
    weather_rx: Option<std::sync::mpsc::Receiver<WeatherUpdate>>,
    weather_path: Option<PathBuf>,
    weather_last_attempt: i64,
    focus: FocusTimer,
    focus_path: Option<PathBuf>,
    calendar: crate::calendar_page::CalendarRuntime,
    theme_phase: Option<&'static str>,
    server: Rc<crate::server_ui::ServerRuntime>,
    /// What each AI provider last reported, and which to feature.
    usage: Rc<RefCell<crate::usage_focus::UsageFocus>>,
    /// Dashboard pages hidden in Settings.
    hidden_pages: [bool; PAGE_COUNT],
    /// Visible slot of each page, or -1000 while hidden.
    page_slots: [i32; PAGE_COUNT],
    /// Healthy auto-refresh interval in seconds from Settings.
    refresh_seconds: i64,
    /// Night clock and page cycling as set.
    idle: glance_core::settings::IdleSettings,
    /// The page to stay on, when one is chosen.
    pinned: Option<Page>,
    night: crate::night::Night,
    /// True while the clock covers the dashboard because the phone is locked.
    lock_clock: bool,
    /// When the phone was last touched, and since when `cycle_page` has been showing.
    touched_ms: f64,
    page_since_ms: f64,
    cycle_page: Page,
    /// Pages stay put until the next double tap.
    page_locked: bool,
    song: SongWatch,
    /// When and where the last tap beside every control ended.
    last_tap: Option<(f64, f32, f32)>,
    /// What the Home feed shows.
    feed: RefCell<Vec<crate::library::FeedRow>>,
}

/// Keeps the minute timer and shared state alive while the UI runs.
pub struct AppRuntime {
    _state: Rc<RefCell<AppState>>,
    _timer: Option<Rc<MinuteTimer>>,
    _ticker: Option<slint::Timer>,
    _accounts: crate::accounts::AccountRuntime,
    _server: Rc<crate::server_ui::ServerRuntime>,
    _lock_timer: slint::Timer,
    _settings: crate::settings_ui::SettingsHandle,
    _launch: crate::launch_ui::LaunchRuntime,
    _location: crate::location_sync::LocationSync,
    _keys: crate::keys_ui::KeysRuntime,
    _provision: crate::provision_ui::ProvisionRuntime,
    _restore: crate::restore_ui::RestoreRuntime,
}

#[cfg(target_os = "android")]
fn open_app_drawer() {
    let Ok(vm) = jni::JavaVM::singleton() else {
        eprintln!("Glance: app drawer failed: Java VM not ready");
        return;
    };
    if let Err(error) = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        let class = crate::android_bridge::activity_class_for(env)?;
        env.call_static_method(
            class,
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
        let class = crate::android_bridge::activity_class_for(env)?;
        let package = env.new_string(package)?;
        let activity = env.new_string(activity)?;
        env.call_static_method(
            class,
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
    swipe_decide: f32,
    swipe_commit: f32,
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
        swipe_decide: ui.get_layout_swipe_decide(),
        swipe_commit: ui.get_layout_swipe_commit(),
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
        // Settings is the configuration screen, not a swipe page; it falls back to Home.
        Page::Home | Page::Settings => 0,
        Page::Calendar => 1,
        Page::World => 2,
        Page::Claude => 3,
        Page::Ship => 4,
        Page::Music => 5,
        Page::System => 6,
        Page::Shortcuts => 7,
        Page::Focus => 8,
        Page::Library => crate::LIBRARY_PAGE_INDEX,
    }
}

fn dot_index(page: Page) -> usize {
    usize::try_from(page_index(page)).unwrap_or(0)
}

fn page_from_index(index: usize) -> Page {
    match index {
        0 => Page::Home,
        1 => Page::Calendar,
        2 => Page::World,
        3 => Page::Claude,
        4 => Page::Ship,
        5 => Page::Music,
        6 => Page::System,
        7 => Page::Shortcuts,
        8 => Page::Focus,
        _ => Page::Library,
    }
}

use crate::PAGE_COUNT;

/// The dashboard pages from left to right. Page numbers stay as they are when this order changes.
const SWIPE_ORDER: [Page; PAGE_COUNT] = [
    Page::Home,
    Page::Music,
    Page::Calendar,
    Page::World,
    Page::Claude,
    Page::Ship,
    Page::System,
    Page::Library,
    Page::Shortcuts,
    Page::Focus,
];

/// The id of a page in the settings.
fn page_id(page: Page) -> &'static str {
    match page {
        Page::Home | Page::Settings => "home",
        Page::Calendar => "calendar",
        Page::World => "world",
        Page::Claude => "claude",
        Page::Ship => "ship",
        Page::Music => "music",
        Page::System => "system",
        Page::Shortcuts => "shortcuts",
        Page::Focus => "focus",
        Page::Library => "library",
    }
}

fn swipe_place(page: Page) -> usize {
    SWIPE_ORDER
        .iter()
        .position(|candidate| *candidate == page)
        .unwrap_or(0)
}

/// The page `steps` to the right in the full order, which is a ring.
fn page_after(page: Page, steps: usize) -> Page {
    SWIPE_ORDER[(swipe_place(page) + steps) % PAGE_COUNT]
}

fn swipe_target(page: Page, dx: f32, commit: f32, hidden: &[bool]) -> Option<Page> {
    if dx <= -commit {
        next_visible(page, hidden)
    } else if dx >= commit {
        previous_visible(page, hidden)
    } else {
        None
    }
}

/// Slowest finger speed that counts as a flick, in logical pixels per millisecond.
const FLICK_SPEED: f32 = 0.11;

/// The page to settle on after a swipe: a flick turns the page over any distance, a flick back
/// keeps it, and a finger at rest decides by distance.
fn release_target(page: Page, dx: f32, speed: f32, commit: f32, hidden: &[bool]) -> Option<Page> {
    if speed.abs() < FLICK_SPEED {
        swipe_target(page, dx, commit, hidden)
    } else if speed.signum() == dx.signum() {
        swipe_target(page, commit * dx.signum(), commit, hidden)
    } else {
        None
    }
}

/// The next page that is not hidden, round the ring; `None` when there is no other.
fn next_visible(page: Page, hidden: &[bool]) -> Option<Page> {
    (1..PAGE_COUNT)
        .map(|steps| page_after(page, steps))
        .find(|page| !hidden.get(dot_index(*page)).copied().unwrap_or(false))
}

/// The previous page that is not hidden, round the ring; `None` when there is no other.
fn previous_visible(page: Page, hidden: &[bool]) -> Option<Page> {
    (1..PAGE_COUNT)
        .map(|steps| page_after(page, PAGE_COUNT - steps))
        .find(|page| !hidden.get(dot_index(*page)).copied().unwrap_or(false))
}

/// Slot for each page in the visible strip, or -1000 while hidden.
fn page_slots(hidden: &[bool; PAGE_COUNT]) -> [i32; PAGE_COUNT] {
    let mut slots = [-1000; PAGE_COUNT];
    let mut slot = 0;
    for page in SWIPE_ORDER {
        let index = dot_index(page);
        if !hidden[index] {
            slots[index] = slot;
            slot += 1;
        }
    }
    slots
}

fn visible_count(hidden: &[bool; PAGE_COUNT]) -> usize {
    hidden.iter().filter(|hidden| !**hidden).count()
}

fn distance_squared(x: f32, y: f32, cx: f32, cy: f32) -> f32 {
    let dx = x - cx;
    let dy = y - cy;
    dx * dx + dy * dy
}

fn drag_page_position(start_position: f32, dx: f32, page_width: f32, count: usize) -> f32 {
    if page_width <= 0.0 {
        return start_position;
    }
    let raw = start_position - dx / page_width;
    if count > 1 {
        return raw;
    }
    // A page on its own follows less and less.
    raw * 0.55 / (1.0 + 0.55 * raw.abs())
}

/// Turns to `page` as if it had been swiped to when it is a neighbour, else at once.
fn turn_to(ui: &GlanceApp, state: &mut AppState, page: Page) {
    let beside = [
        next_visible(state.page, &state.hidden_pages),
        previous_visible(state.page, &state.hidden_pages),
    ]
    .contains(&Some(page));
    if !beside {
        set_page_now(ui, state, page);
        return;
    }
    state.page = page;
    let slot = state.page_slots[dot_index(page)].max(0);
    state.highlighted_dot = slot;
    ui.set_page_index(page_index(page));
    ui.set_highlighted_dot(slot);
    ui.invoke_page_settle(slot as f32, 0.0);
}

fn go_home(ui: &GlanceApp, state: &mut AppState) {
    state.gesture = Gesture::None;
    state.touched_ms = mono_ms(state);
    if state.page == Page::Home {
        if ui.get_page_dragging() {
            set_page_now(ui, state, Page::Home);
        }
    } else {
        if !ui.get_lift_held() {
            ui.set_lift_drag(0.0);
            ui.set_lift_drag_x(0.0);
        }
        ui.set_lift_page(page_index(state.page));
        set_page_now(ui, state, Page::Home);
        ui.invoke_lift_settle(true);
    }
}

/// Page cycling waits this long after a touch.
const TOUCH_REST_MS: f64 = 20_000.0;

/// Two taps this close in time and place are one double tap.
const DOUBLE_TAP_MS: f64 = 400.0;
const DOUBLE_TAP_REACH: f32 = 48.0;

/// A tap beside every control; the second one in a row keeps the pages still, or lets them go.
fn page_tapped(ui: &GlanceApp, state: &mut AppState, x: f32, y: f32) {
    let now = mono_ms(state);
    let double = state.last_tap.take().is_some_and(|(at, last_x, last_y)| {
        now - at <= DOUBLE_TAP_MS
            && distance_squared(x, y, last_x, last_y) <= DOUBLE_TAP_REACH * DOUBLE_TAP_REACH
    });
    if double {
        state.page_locked = !state.page_locked;
        ui.set_page_locked(state.page_locked);
    } else {
        state.last_tap = Some((now, x, y));
    }
}

/// The page waits this long after a touch before it turns to Music.
const SONG_TOUCH_REST_MS: f64 = 4_000.0;
/// A song that could not be shown by then is not news any more.
const SONG_NEWS_MS: f64 = 20_000.0;

/// Notices when another song starts on the computer.
#[derive(Debug, Default)]
struct SongWatch {
    /// Title and artist last heard, or `Some(None)` after silence. `None` until the computer
    /// first tells, so that opening the app during a song is no change.
    heard: Option<Option<(String, Option<String>)>>,
    /// Until when a new song may still turn the page.
    due_until: Option<f64>,
}

impl SongWatch {
    /// Takes the latest media value. Without one the computer is away, which says nothing.
    fn hear(&mut self, media: Option<&crate::server_model::MediaData>, now: f64) {
        let Some(media) = media else {
            return;
        };
        let song = media
            .title
            .clone()
            .map(|title| (title, media.artist.clone()));
        if self.heard.as_ref() == Some(&song) {
            return;
        }
        // A song picked while paused counts once it plays.
        if song.is_some() && !media.playing && self.heard.is_some() {
            return;
        }
        let started = self.heard.is_some() && song.is_some();
        self.heard = Some(song);
        self.due_until = started.then_some(now + SONG_NEWS_MS);
    }
}

/// Turns to Music when another song started, unless the phone is locked, dark or in use.
fn follow_song(
    ui: &GlanceApp,
    state: &mut AppState,
    media: Option<&crate::server_model::MediaData>,
) {
    let now = mono_ms(state);
    state.song.hear(media, now);
    let Some(until) = state.song.due_until else {
        return;
    };
    if now > until
        || state.page == Page::Music
        || !state.idle.follow_music
        || state.page_locked
        || state.hidden_pages[dot_index(Page::Music)]
    {
        state.song.due_until = None;
        return;
    }
    if state.night.is_on()
        || state.lock_clock
        || crate::launch_ui::overlay_open(ui)
        || !matches!(state.gesture, Gesture::None)
        || now - state.touched_ms < SONG_TOUCH_REST_MS
    {
        return;
    }
    state.song.due_until = None;
    turn_to(ui, state, Page::Music);
}

/// Once a second: the night clock, then the page cycle.
fn idle_tick(ui: &GlanceApp, state: &mut AppState) {
    let now = mono_ms(state);
    let covered = crate::launch_ui::overlay_open(ui) || !matches!(state.gesture, Gesture::None);
    if covered {
        state.touched_ms = now;
    }
    let lux = if state.idle.night_clock {
        crate::android_bridge::light_lux()
    } else {
        None
    };
    let in_use = covered || now - state.touched_ms < 1500.0;
    if state.night.tick(now, lux, in_use) {
        show_night(ui, state);
    }
    if state.night.is_on() || state.lock_clock {
        let (x, y) = state.night.shift(now);
        ui.set_night_shift_x(x);
        ui.set_night_shift_y(y);
    }

    if state.page != state.cycle_page
        || state.page_locked
        || state.night.is_on()
        || state.lock_clock
        || covered
    {
        state.cycle_page = state.page;
        state.page_since_ms = now;
        return;
    }
    let stay = f64::from(state.idle.effective_seconds()) * 1000.0;
    if now - state.page_since_ms < stay || now - state.touched_ms < TOUCH_REST_MS {
        return;
    }
    let target = match state.pinned {
        Some(page) => Some(page),
        None if state.idle.cycle_pages => next_visible(state.page, &state.hidden_pages),
        None => None,
    };
    if let Some(page) = target
        && page != state.page
    {
        turn_to(ui, state, page);
    }
}

/// Puts the clock over the dashboard while the phone is locked. Android may show the app over the
/// lock screen only while the clock is there, so nothing else can be read on a locked phone.
fn follow_lock(ui: &GlanceApp, state: &mut AppState, locked: bool) {
    let on = locked && state.idle.lock_clock;
    if state.lock_clock == on {
        return;
    }
    state.lock_clock = on;
    if !on {
        crate::android_bridge::set_show_when_locked(false);
        state.touched_ms = mono_ms(state);
    }
    show_night(ui, state);
    if on {
        crate::android_bridge::set_show_when_locked(true);
    }
}

fn show_night(ui: &GlanceApp, state: &AppState) {
    let on = state.night.is_on();
    ui.set_night_open(on || state.lock_clock);
    // In a lit room the lock clock is there to be read.
    ui.set_night_bright(!on);
    crate::android_bridge::set_night_dim(on);
}

/// Meetings, shows and movies on Home, set only when a line changes.
fn refresh_feed(ui: &GlanceApp, state: &AppState) {
    if state.fixed {
        return;
    }
    let now = now_instant(state);
    let (mut next, mut recent) = state.calendar.feed_items(now);
    let (shows, arrived) = crate::library::feed_items(&state.server.snapshot().library, now);
    next.extend(shows);
    recent.extend(arrived);
    let feed = crate::library::build_feed(next, recent, now, &state.home_place.zone);
    if *state.feed.borrow() != feed {
        crate::library::apply_feed(ui, &feed);
        state.feed.replace(feed);
    }
}

fn set_page_now(ui: &GlanceApp, state: &mut AppState, page: Page) {
    state.page = page;
    let slot = state.page_slots[dot_index(page)].max(0);
    state.highlighted_dot = slot;
    ui.invoke_page_jump(slot as f32);
    ui.set_page_index(page_index(page));
    ui.set_highlighted_dot(slot);
}

fn home_clock(state: &AppState) -> Result<ClockModel, ClockError> {
    ClockModel::from_instant(state.instant, &state.home_place.zone, state.world_options)
}

fn mono_ms(state: &AppState) -> f64 {
    state.started.elapsed().as_secs_f64() * 1000.0
}

fn world_track(ui: &GlanceApp, state: &AppState) -> Result<DialTrack, DialError> {
    DialTrack::new(
        &state.places,
        &state.home_place,
        state.instant,
        state.world_options,
        ui.get_world_portrait(),
        ui.get_world_scale(),
    )
}

fn world_render(ui: &GlanceApp, state: &AppState) -> Option<DialRender> {
    let track = world_track(ui, state).ok()?;
    let pos = state.dial.current_pos(mono_ms(state));
    let selected = track.closest_index(pos);
    let city = track.cities.get(selected)?;
    let place = if city.is_home {
        state.home_place.clone()
    } else {
        city.place_index
            .and_then(|index| state.places.get(index))
            .cloned()
            .unwrap_or_else(|| state.home_place.clone())
    };
    let weather = weather::display_for(&state.weather_cache, &place, now_secs(state));
    Some(track.render(pos, Some(&weather)))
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
fn apply_settings(
    ui: &GlanceApp,
    state: &mut AppState,
    settings: &glance_core::settings::AppSettings,
) {
    state.home_place = places::home_place_from_saved(&settings.effective_home());
    state.places = settings.places.iter().map(places::from_saved).collect();
    state.world_options = ClockOptions {
        twelve_hour: settings.clock.twelve_hour,
        nepali_digits: settings.clock.nepali_digits,
    };
    state.theme_phase = settings.theme.phase();
    state.refresh_seconds = i64::from(settings.refresh.effective_minutes()) * 60;
    crate::remote::set_refresh_minutes(settings.refresh.effective_minutes());
    state.dial = DialSession::new(0.0);
    state.idle = settings.idle.clone();
    state.pinned = settings
        .idle
        .pinned(&settings.pages)
        .and_then(|id| SWIPE_ORDER.into_iter().find(|page| page_id(*page) == id));

    let mut hidden = [false; PAGE_COUNT];
    let mut art = Vec::with_capacity(PAGE_COUNT);
    for (index, hidden) in hidden.iter_mut().enumerate() {
        let id = page_id(page_from_index(index));
        *hidden = settings.pages.is_hidden(id);
        art.push(!settings.pages.is_plain(id));
    }
    state.hidden_pages = hidden;
    state.page_slots = page_slots(&hidden);
    ui.set_page_slots(ModelRc::new(VecModel::from(state.page_slots.to_vec())));
    ui.set_page_count(i32::try_from(visible_count(&hidden)).unwrap_or(1));
    ui.set_page_art(ModelRc::new(VecModel::from(art)));

    let mut page = state.page;
    if hidden[dot_index(page)] {
        page = previous_visible(page, &hidden)
            .or_else(|| next_visible(page, &hidden))
            .unwrap_or(Page::Home);
    }
    set_page_now(ui, state, page);
}

/// Redraws only the World page, once per frame while its dial turns.
fn refresh_world(ui: &GlanceApp, state: &AppState) {
    if let Some(render) = world_render(ui, state) {
        world_page::apply_to_ui(ui, &render);
    }
}

fn refresh_all(ui: &GlanceApp, state: &AppState) {
    let now_seconds = now_secs(state);
    if let Ok(clock) = home_clock(state) {
        let view = home_view(&clock, sample::home_meta());
        ui.set_home_hh(view.hh);
        ui.set_home_mm(view.mm);
        ui.set_home_weekday(view.weekday);
        ui.set_home_day_name(view.day_name);
        ui.set_home_day(view.day);
        ui.set_home_date(view.date);
        ui.set_home_month_year(view.month_year);
        ui.set_home_np_day(view.np_day);
        ui.set_home_np_month_year(view.np_month_year);
        // The same digits as the clock; only Bikram Sambat dates are always Nepali.
        let nepali = state.world_options.nepali_digits;
        let home_weather =
            weather::display_for(&state.weather_cache, &state.home_place, now_seconds);
        let temp = home_weather.temperature.map_or_else(
            || "–".to_owned(),
            |value| localize_temperature(value, nepali),
        );
        let detail = if home_weather.missing {
            String::new()
        } else {
            let high = home_weather.high.map_or_else(
                || "–".to_owned(),
                |value| localize_temperature(value, nepali),
            );
            let low = home_weather.low.map_or_else(
                || "–".to_owned(),
                |value| localize_temperature(value, nepali),
            );
            let mut line = format!("high {high}, low {low}");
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
    refresh_world(ui, state);
    let phase = state.theme_phase.map_or_else(
        || home_clock(state).map_or_else(|_| "day".to_owned(), |clock| clock.phase),
        str::to_owned,
    );
    let helper_snapshot = state.server.snapshot();
    let helper = crate::work::HelperWork {
        usage: helper_snapshot.usage,
        activity: helper_snapshot.ai_activity,
        work: helper_snapshot.work,
        ship: helper_snapshot.ship,
    };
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
    crate::work::apply_to_ui(
        ui,
        state.instant,
        &phase,
        &helper,
        &mut state.usage.borrow_mut(),
    );
    state.calendar.apply_to_ui(ui, now_instant(state), &phase);
    refresh_feed(ui, state);
    ui.set_page_index(page_index(state.page));
    ui.set_highlighted_dot(state.highlighted_dot);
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
        // Saved settings are authoritative, including an empty list: a new install shows only
        // Home, and a user who removed every city must not get the sample cities back.
        let saved: Vec<Place> = settings.places.iter().map(places::from_saved).collect();
        return (saved, home);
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

/// Whether the tap hit one of the timer's controls.
fn handle_focus_tap(ui: &GlanceApp, state: &mut AppState, x: f32, y: f32, g: &Geometry) -> bool {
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
    handled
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

fn ensure_world_timer(
    timer: &Rc<slint::Timer>,
    weak: slint::Weak<GlanceApp>,
    state: Rc<RefCell<AppState>>,
) {
    let timer_weak = Rc::downgrade(timer);
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(16),
        move || {
            let Some(ui) = weak.upgrade() else {
                if let Some(timer) = timer_weak.upgrade() {
                    timer.stop();
                }
                return;
            };
            let (changed, haptic, still) = {
                let Ok(mut state_ref) = state.try_borrow_mut() else {
                    return;
                };
                let Ok(track) = world_track(&ui, &state_ref) else {
                    return;
                };
                let now = mono_ms(&state_ref);
                let result = state_ref.dial.advance(now, &track);
                (result.changed, result.haptic, state_ref.dial.is_gliding())
            };
            if let Some(kind) = haptic {
                crate::android_bridge::haptic(kind);
            }
            if changed && let Ok(state_ref) = state.try_borrow() {
                refresh_world(&ui, &state_ref);
            }
            if !still && let Some(timer) = timer_weak.upgrade() {
                timer.stop();
            }
        },
    );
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
    ClockModel::from_instant(instant, &home_place.zone, home_options)?;
    DialTrack::new(
        &places,
        &home_place,
        instant,
        world_options,
        ui.get_world_portrait(),
        ui.get_world_scale(),
    )?;

    ui.set_extra_inset_left(options.insets.left);
    ui.set_extra_inset_right(options.insets.right);
    let first_slot = page_slots(&[false; PAGE_COUNT])[dot_index(options.page)];
    ui.invoke_page_jump(first_slot as f32);
    ui.set_calendar_accounts_open(options.calendar_accounts);
    let accounts_runtime = crate::accounts::attach(ui, options);
    crate::permissions_ui::attach(ui);
    let logs_dir = options
        .data_dir
        .clone()
        .or_else(crate::storage::platform_data_dir)
        .unwrap_or_else(|| std::env::temp_dir().join("glance-data"));
    crate::logs::init(&logs_dir);
    crate::logs_ui::attach(ui);
    let settings_handle = crate::settings_ui::SettingsHandle::open(options);
    let server_runtime = Rc::new(crate::server_ui::ServerRuntime::start(options));
    server_runtime.bind_callbacks(ui);
    server_runtime.sync_to_ui(ui, "UTC");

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
    let calendar = crate::calendar_page::CalendarRuntime::new(instant);

    let state = Rc::new(RefCell::new(AppState {
        fixed: options.at.is_some(),
        instant,
        started: Instant::now(),
        world_options,
        places,
        home_place,
        page: if options.page == Page::Settings {
            Page::Home
        } else {
            options.page
        },
        dial: DialSession::new(0.0),
        highlighted_dot: first_slot,
        gesture: Gesture::None,
        music_playing: false,
        music_volume: 0.0,
        weather_cache,
        weather_rx: None,
        weather_path,
        weather_last_attempt: 0,
        theme_phase: None,
        usage: Rc::default(),
        focus,
        focus_path,
        calendar,
        server: server_runtime.clone(),
        hidden_pages: [false; PAGE_COUNT],
        page_slots: page_slots(&[false; PAGE_COUNT]),
        refresh_seconds: i64::from(
            glance_core::settings::RefreshSettings::default().effective_minutes(),
        ) * 60,
        idle: glance_core::settings::IdleSettings::default(),
        pinned: None,
        night: crate::night::Night::default(),
        lock_clock: false,
        touched_ms: 0.0,
        page_since_ms: 0.0,
        cycle_page: Page::Home,
        page_locked: false,
        song: SongWatch::default(),
        last_tap: None,
        feed: RefCell::default(),
    }));

    if options.at.is_none() {
        let initial = settings_handle.settings();
        apply_settings(ui, &mut state.borrow_mut(), &initial);
    }
    let initial_pos = {
        let state_ref = state.borrow();
        world_track(ui, &state_ref)
            .map(|track| track.start_pos(options.world_start.as_deref()))
            .unwrap_or(0.0)
    };
    state.borrow_mut().dial = DialSession::new(initial_pos);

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
                state_ref.refresh_seconds,
            )
        };
        if needs_refresh {
            start_weather_fetch(&mut state.borrow_mut(), now_seconds);
        }
    }

    crate::ridge::attach(ui);
    pages::apply_to_ui(ui, options.empty, false, 0.0);
    crate::settings_ui::attach(ui, settings_handle.clone());
    crate::config_ui::attach(ui, settings_handle.clone());
    let launch_runtime = crate::launch_ui::attach(ui, options);
    let location_runtime = crate::location_sync::attach(ui, settings_handle.clone(), options);
    let keys_runtime = crate::keys_ui::attach(ui, options.data_dir.as_deref(), network_enabled);
    let remote_worker = keys_runtime.worker();
    let restore_runtime =
        crate::restore_ui::attach(ui, server_runtime.handle(), settings_handle.clone());
    let provision_runtime = crate::provision_ui::attach(
        ui,
        server_runtime.handle(),
        options.data_dir.as_deref(),
        accounts_runtime.clone(),
        keys_runtime.worker(),
    );
    {
        let state_ref = state.borrow();
        refresh_all(ui, &state_ref);
    }

    {
        let state = state.borrow();
        let (usage, fixed, instant) = (state.usage.clone(), state.fixed, state.instant);
        crate::work::bind_usages(
            ui,
            &usage,
            move || {
                if fixed { instant } else { Timestamp::now() }
            },
        );
    }

    let weak = ui.as_weak();
    let world_timer = Rc::new(slint::Timer::default());
    {
        let state = state.clone();
        let weak = weak.clone();
        let world_timer = world_timer.clone();
        ui.on_pointer_down(move |x, y| {
            if let Some(ui) = weak.upgrade()
                && !ui.get_calendar_accounts_open()
                && !ui.get_server_open()
                && !ui.get_pairing_open()
                && !ui.get_permissions_open()
                && !ui.get_logs_open()
                && !ui.get_config_open()
                && !ui.get_keys_open()
                && !ui.get_provision_open()
                && let Ok(mut state_ref) = state.try_borrow_mut()
            {
                handle_down(&ui, &mut state_ref, x, y);
                if matches!(state_ref.gesture, Gesture::Dial) {
                    world_timer.stop();
                }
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
                && !ui.get_logs_open()
                && !ui.get_config_open()
                && !ui.get_keys_open()
                && !ui.get_provision_open()
                && let Ok(mut state_ref) = state.try_borrow_mut()
            {
                handle_move(&ui, &mut state_ref, x, y);
            }
        });
    }
    {
        let state = state.clone();
        let weak = weak.clone();
        let world_timer = world_timer.clone();
        ui.on_pointer_up(move |x, y| {
            if let Some(ui) = weak.upgrade()
                && !ui.get_calendar_accounts_open()
                && !ui.get_server_open()
                && !ui.get_pairing_open()
                && !ui.get_permissions_open()
                && !ui.get_logs_open()
                && !ui.get_config_open()
                && !ui.get_keys_open()
                && !ui.get_provision_open()
                && let Ok(mut state_ref) = state.try_borrow_mut()
            {
                handle_up(&ui, &mut state_ref, x, y);
                if state_ref.dial.is_gliding() {
                    drop(state_ref);
                    ensure_world_timer(&world_timer, weak.clone(), state.clone());
                }
            }
        });
    }
    {
        let state = state.clone();
        let weak = weak.clone();
        let world_timer = world_timer.clone();
        ui.on_pointer_cancel(move || {
            if let Some(ui) = weak.upgrade()
                && let Ok(mut state_ref) = state.try_borrow_mut()
            {
                world_timer.stop();
                let was_dial = matches!(state_ref.gesture, Gesture::Dial);
                state_ref.gesture = Gesture::None;
                if ui.get_lift_held() {
                    ui.invoke_lift_settle(false);
                }
                if was_dial {
                    let now = mono_ms(&state_ref);
                    state_ref.dial.cancel(now);
                    refresh_all(&ui, &state_ref);
                }
                state_ref.highlighted_dot = state_ref.page_slots[dot_index(state_ref.page)].max(0);
                ui.set_highlighted_dot(state_ref.highlighted_dot);
                ui.invoke_page_settle(state_ref.highlighted_dot as f32, 0.0);
            }
        });
    }
    ui.on_open_app_drawer(open_app_drawer);
    {
        let state = state.clone();
        ui.on_touched(move || {
            if let Ok(mut state_ref) = state.try_borrow_mut() {
                state_ref.touched_ms = mono_ms(&state_ref);
                // The tap went to a control.
                state_ref.last_tap = None;
            }
        });
    }
    {
        let state = state.clone();
        let weak = weak.clone();
        ui.on_go_home(move || {
            if let Some(ui) = weak.upgrade()
                && let Ok(mut state_ref) = state.try_borrow_mut()
            {
                go_home(&ui, &mut state_ref);
            }
        });
    }
    {
        let state = state.clone();
        let weak = weak.clone();
        ui.on_night_woken(move || {
            if let Some(ui) = weak.upgrade()
                && let Ok(mut state_ref) = state.try_borrow_mut()
            {
                if state_ref.lock_clock {
                    crate::android_bridge::unlock_phone();
                    return;
                }
                let now = mono_ms(&state_ref);
                state_ref.night.wake(now);
                state_ref.touched_ms = now;
                show_night(&ui, &state_ref);
            }
        });
    }
    ui.on_launch_app(|package, activity| {
        launch_app(package.as_str(), activity.as_str());
    });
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
    if let Some(handle) = server_runtime.handle() {
        // Live: the buttons drive the selected helper's media session; the
        // helper's next `media` update refreshes the page.
        let bind = |action: &'static str| {
            let handle = handle.clone();
            move || {
                let _ = handle.media_action(action);
            }
        };
        ui.on_music_prev(bind("previous"));
        ui.on_music_play(bind("play_pause"));
        ui.on_music_next(bind("next"));
        ui.on_music_volume_up(bind("volume_up"));
        ui.on_music_volume_down(bind("volume_down"));
    } else {
        bind_local_music(ui, &state, &weak);
    }
    {
        let weak = ui.as_weak();
        let handle = server_runtime.handle();
        ui.on_shortcut_action(move |id| {
            if let Some(ui) = weak.upgrade() {
                match id.as_str() {
                    "server" => ui.set_server_open(true),
                    tile => {
                        if let Some(handle) = &handle {
                            let _ = handle.shortcut(tile);
                        }
                    }
                }
            }
        });
    }
    if let Some(handle) = server_runtime.handle() {
        let _ = handle.set_sources(settings_handle.settings().sources);
        let settings = settings_handle.clone();
        // `computer` counts the paired computers; -1 is automatic.
        ui.on_config_pick_source(move |index, computer| {
            let snapshot = handle.snapshot();
            let computer = usize::try_from(computer).ok();
            let purpose = usize::try_from(index)
                .ok()
                .and_then(|index| Purpose::ALL.get(index).copied());
            let Some(purpose) = purpose else {
                // The last row is the selected computer.
                if let Some(helper) = computer.and_then(|index| snapshot.helpers.get(index)) {
                    let _ = handle.select_server(&helper.id);
                }
                return;
            };
            let id = computer
                .and_then(|index| snapshot.helpers.get(index))
                .map_or_else(String::new, |helper| helper.id.clone());
            let _ = settings.update(|settings| settings.sources.set(purpose, id));
            let _ = handle.set_sources(settings.settings().sources);
        });
    }
    {
        let state = state.clone();
        let weak = weak.clone();
        ui.on_viewport_changed(move || {
            if let Some(ui) = weak.upgrade()
                && let Ok(state_ref) = state.try_borrow()
            {
                refresh_all(&ui, &state_ref);
            }
        });
    }

    {
        let state = state.clone();
        let weak = weak.clone();
        let remote = remote_worker.clone();
        let helpers = server_runtime.handle();
        ui.on_refresh_page(move |index| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            ui.invoke_touched();
            match index {
                0 | 2 => {
                    if network_enabled
                        && let Ok(mut state_ref) = state.try_borrow_mut()
                        && !state_ref.fixed
                    {
                        start_weather_fetch(&mut state_ref, Timestamp::now().as_second());
                    }
                }
                1 => {
                    let now = Timestamp::now();
                    if let Ok(state_ref) = state.try_borrow() {
                        state_ref.calendar.refresh_device(now);
                    }
                    ui.invoke_sync_now();
                    if let Ok(state_ref) = state.try_borrow() {
                        refresh_all(&ui, &state_ref);
                    }
                }
                // AI Usages and Ship: from the web, or pushed by the helper.
                3 | 4 => {
                    if let Some(worker) = &remote {
                        worker.wake();
                    }
                    if let Some(handle) = &helpers {
                        handle.refresh();
                    }
                    if let Ok(state_ref) = state.try_borrow() {
                        refresh_all(&ui, &state_ref);
                    }
                }
                // Music and System: the helper pushes these, so ask it to send
                // them again, or retry now if it is not connected.
                5 | 6 | crate::LIBRARY_PAGE_INDEX => {
                    if let Some(handle) = &helpers {
                        handle.refresh();
                    }
                }
                _ => {}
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

    let lock_timer = slint::Timer::default();
    {
        let state = state.clone();
        let weak = weak.clone();
        // Often enough to cover the dashboard while the screen is still going dark.
        lock_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(200),
            move || {
                if let Some(ui) = weak.upgrade()
                    && let Ok(mut state_ref) = state.try_borrow_mut()
                {
                    follow_lock(&ui, &mut state_ref, crate::android_bridge::phone_locked());
                }
            },
        );
    }

    let ticker = if options.at.is_none() {
        let state = state.clone();
        let server = server_runtime.clone();
        let settings_handle = settings_handle.clone();
        let weak = weak.clone();
        let world_timer = world_timer.clone();
        let remote = remote_worker;
        let timer = slint::Timer::default();
        let mut last_helper: Option<crate::work::HelperWork> = None;
        let usage = state.borrow().usage.clone();
        timer.start(
            slint::TimerMode::Repeated,
            Duration::from_secs(1),
            move || {
                if let Some(ui) = weak.upgrade() {
                    let zone = state
                        .try_borrow()
                        .map(|state_ref| state_ref.home_place.zone.clone());
                    // Busy state: the next tick, a second later, does it.
                    if let Ok(zone) = zone {
                        server.sync_to_ui(&ui, &zone);
                        if ui.get_config_open() {
                            server.show_sources(&ui, &settings_handle.settings().sources);
                        }
                    }
                    let snapshot = server.snapshot();
                    let helper = crate::work::HelperWork {
                        usage: snapshot.usage,
                        activity: snapshot.ai_activity,
                        work: snapshot.work,
                        ship: snapshot.ship,
                    };
                    let (now, phase) = state.try_borrow().map_or_else(
                        |_| (Timestamp::now(), ui.get_home_phase().to_string()),
                        |state_ref| {
                            let phase = state_ref.theme_phase.map_or_else(
                                || {
                                    home_clock(&state_ref)
                                        .map_or_else(|_| "day".to_owned(), |clock| clock.phase)
                                },
                                str::to_owned,
                            );
                            (state_ref.instant, phase)
                        },
                    );
                    if last_helper.as_ref() != Some(&helper) {
                        crate::work::apply_to_ui(
                            &ui,
                            now,
                            &phase,
                            &helper,
                            &mut usage.borrow_mut(),
                        );
                        last_helper = Some(helper);
                    }
                    if settings_handle.take_dirty()
                        && let Ok(mut state_ref) = state.try_borrow_mut()
                    {
                        apply_settings(&ui, &mut state_ref, &settings_handle.settings());
                        if let Some(worker) = &remote {
                            worker.reschedule();
                        }
                        let now_seconds = Timestamp::now().as_second();
                        start_weather_fetch(&mut state_ref, now_seconds);
                        refresh_all(&ui, &state_ref);
                    }
                }
                let mut start_world_timer = false;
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
                            state_ref.refresh_seconds,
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
                    let calendar_changed =
                        state_ref
                            .calendar
                            .poll(now, calendar_active, state_ref.refresh_seconds);
                    let now_world = mono_ms(&state_ref);
                    let mut world_changed = false;
                    if (state_ref.dial.is_gliding()
                        || state_ref
                            .dial
                            .idle_deadline_ms
                            .is_some_and(|deadline| now_world >= deadline))
                        && let Ok(track) = world_track(&ui, &state_ref)
                    {
                        let step = state_ref.dial.advance(now_world, &track);
                        if let Some(kind) = step.haptic {
                            crate::android_bridge::haptic(kind);
                        }
                        world_changed = step.changed;
                    }
                    start_world_timer = state_ref.dial.is_gliding();
                    let media = state_ref.server.snapshot().media;
                    follow_song(&ui, &mut state_ref, media.as_ref().map(|media| &media.data));
                    idle_tick(&ui, &mut state_ref);
                    refresh_feed(&ui, &state_ref);
                    if focus_changed
                        || running
                        || weather_changed
                        || calendar_changed
                        || world_changed
                    {
                        refresh_all(&ui, &state_ref);
                    }
                }
                if start_world_timer {
                    ensure_world_timer(&world_timer, weak.clone(), state.clone());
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
        _lock_timer: lock_timer,
        _settings: settings_handle,
        _launch: launch_runtime,
        _location: location_runtime,
        _keys: keys_runtime,
        _provision: provision_runtime,
        _restore: restore_runtime,
    })
}

/// Standalone (no helper manager): the Music buttons only change the page locally.
fn bind_local_music(ui: &GlanceApp, state: &Rc<RefCell<AppState>>, weak: &slint::Weak<GlanceApp>) {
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
}

fn handle_down(ui: &GlanceApp, state: &mut AppState, x: f32, y: f32) {
    state.gesture = Gesture::None;
    state.touched_ms = mono_ms(state);
    state.highlighted_dot = state.page_slots[dot_index(state.page)].max(0);
    ui.set_highlighted_dot(state.highlighted_dot);
    // A touch on AI Usages restarts the pin timeout.
    if state.page == Page::Claude {
        let now = now_instant(state);
        state.usage.borrow_mut().touch(now);
    }

    if state.page == Page::World {
        let dial_geo = DialGeometry::new(ui.get_world_portrait(), ui.get_world_scale());
        let band = dial_geo.touch_band_height() as f32;
        if y >= 0.0 && y <= band {
            let now = mono_ms(state);
            let was_gliding = state.dial.is_gliding();
            state.dial.touch_down(f64::from(x), now);
            state.gesture = Gesture::Dial;
            if was_gliding {
                refresh_all(ui, state);
            }
            return;
        }
    }
    // A page still on its way is caught where it is.
    let position = ui.get_page_position();
    if (position - state.highlighted_dot as f32).abs() > 0.001 {
        ui.set_page_drag(position);
        ui.set_page_dragging(true);
    }
    state.gesture = Gesture::Swipe {
        start_x: x,
        start_y: y,
        grab_x: x,
        grab_position: position,
        speed: Speed::new(x, mono_ms(state)),
        decision: Decision::Pending,
    };
}

fn handle_move(ui: &GlanceApp, state: &mut AppState, x: f32, y: f32) {
    let g = geometry(ui);
    match state.gesture {
        Gesture::None => {}
        Gesture::Dial => {
            if let Ok(track) = world_track(ui, state) {
                let now = mono_ms(state);
                let step = state.dial.drag_to(f64::from(x), now, &track);
                if let Some(kind) = step.haptic {
                    crate::android_bridge::haptic(kind);
                }
                if step.changed {
                    refresh_world(ui, state);
                }
            }
        }
        Gesture::Swipe {
            start_x,
            start_y,
            mut grab_x,
            mut grab_position,
            mut speed,
            mut decision,
        } => {
            speed.moved(x, mono_ms(state));
            let dx = x - start_x;
            let dy = y - start_y;
            if decision == Decision::Pending {
                if dx.abs() < g.swipe_decide && dy.abs() < g.swipe_decide {
                    return;
                }
                decision = if dx.abs() > 1.5 * dy.abs() {
                    Decision::Horizontal
                } else if start_y >= g.swipe_up_start && dy < 0.0 && state.page != Page::Home {
                    ui.set_lift_page(page_index(state.page));
                    Decision::Up
                } else {
                    Decision::Ignored
                };
                // The page starts to follow from here, so it does not jump by the distance the
                // finger needed to show its direction.
                grab_x = x;
                grab_position = ui.get_page_position();
            }
            if decision == Decision::Up {
                // From where the finger showed its direction, so the page does not jump.
                let lifted = (-dy - g.swipe_decide).max(0.0) / ui.get_layout_page_height().max(1.0);
                ui.set_lift_drag(lifted);
                ui.set_lift_drag_x(dx);
                ui.set_lift_held(true);
            }
            if decision == Decision::Horizontal {
                let count = visible_count(&state.hidden_pages);
                let position = drag_page_position(grab_position, x - grab_x, g.page_width, count);
                ui.set_page_drag(position);
                ui.set_page_dragging(true);
                let target = swipe_target(state.page, dx, g.swipe_commit, &state.hidden_pages);
                state.highlighted_dot = target
                    .map_or(state.page_slots[dot_index(state.page)], |page| {
                        state.page_slots[dot_index(page)]
                    });
                ui.set_highlighted_dot(state.highlighted_dot);
            }
            state.gesture = Gesture::Swipe {
                start_x,
                start_y,
                grab_x,
                grab_position,
                speed,
                decision,
            };
        }
    }
}

fn handle_up(ui: &GlanceApp, state: &mut AppState, x: f32, y: f32) {
    if matches!(state.gesture, Gesture::Swipe { .. }) {
        handle_move(ui, state, x, y);
    }
    let g = geometry(ui);
    match state.gesture {
        Gesture::None => {}
        Gesture::Dial => {
            state.gesture = Gesture::None;
            let Ok(track) = world_track(ui, state) else {
                return;
            };
            let now = mono_ms(state);
            let result = state.dial.touch_up(now, &track);
            if !result.dragged {
                let pos = state.dial.current_pos(now);
                let render = track.render(pos, None);
                if let Some(city) = render.hit_label(x, y) {
                    state.dial.tap_city(city, now, &track);
                } else if render.hit_readout(x, y) {
                    state.dial.tap_home(now, &track);
                }
            }
            refresh_all(ui, state);
        }
        Gesture::Swipe {
            start_x,
            start_y,
            speed,
            decision,
            ..
        } => {
            let dx = x - start_x;
            let dy = y - start_y;
            if decision != Decision::Horizontal
                && start_y >= g.swipe_up_start
                && dy <= -g.swipe_commit
            {
                go_home(ui, state);
                refresh_all(ui, state);
                return;
            }
            if decision == Decision::Up {
                ui.invoke_lift_settle(false);
            }
            if decision != Decision::Horizontal
                && dx.abs() <= g.swipe_decide
                && dy.abs() <= g.swipe_decide
            {
                if state.page == Page::Focus && handle_focus_tap(ui, state, x, y, &g) {
                    state.last_tap = None;
                } else {
                    page_tapped(ui, state, x, y);
                }
            } else if decision == Decision::Horizontal {
                let speed = speed.at_release(mono_ms(state));
                if let Some(page) =
                    release_target(state.page, dx, speed, g.swipe_commit, &state.hidden_pages)
                {
                    state.page = page;
                }
                let index = page_index(state.page);
                let slot = state.page_slots[usize::try_from(index).unwrap_or(0)].max(0);
                state.highlighted_dot = slot;
                ui.set_page_index(index);
                ui.set_highlighted_dot(slot);
                ui.invoke_page_settle(slot as f32, -speed * 1000.0 / g.page_width.max(1.0));
                // Every page is up to date already; refreshing them all here would cost the
                // settling page its first frames.
                state.gesture = Gesture::None;
                return;
            }
            if ui.get_page_dragging() {
                ui.invoke_page_settle(state.page_slots[dot_index(state.page)].max(0) as f32, 0.0);
            }
            state.gesture = Gesture::None;
            state.highlighted_dot = state.page_slots[dot_index(state.page)].max(0);
            refresh_all(ui, state);
        }
    }
    state.highlighted_dot = state.page_slots[dot_index(state.page)].max(0);
    ui.set_highlighted_dot(state.highlighted_dot);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn page_index_matches_dot_order() {
        assert_eq!(page_index(Page::Home), 0);
        assert_eq!(page_index(Page::Calendar), 1);
        assert_eq!(page_index(Page::World), 2);
        assert_eq!(page_index(Page::Claude), 3);
        assert_eq!(page_index(Page::Ship), 4);
        assert_eq!(page_index(Page::Music), 5);
        assert_eq!(page_index(Page::System), 6);
        assert_eq!(page_index(Page::Shortcuts), 7);
        assert_eq!(page_index(Page::Focus), 8);
        assert_eq!(page_index(Page::Settings), 0);
        assert_eq!(page_index(Page::Library), crate::LIBRARY_PAGE_INDEX);
    }

    #[test]
    fn page_refresh_callbacks_dispatch_without_spawning_network_work_when_fixed() {
        let ui = crate::test_platform::test_ui();
        let options = Options {
            at: Some("2026-12-16T12:09:00Z".parse().unwrap()),
            ..Options::default()
        };
        let _runtime = attach(&ui, &options).unwrap();
        for index in 0..=6 {
            ui.invoke_refresh_page(index);
        }
        ui.invoke_refresh_page(99);
    }

    #[test]
    fn the_pages_are_a_ring_in_the_order_of_the_settings() {
        let shown = [false; PAGE_COUNT];
        assert_eq!(next_visible(Page::Home, &shown), Some(Page::Music));
        assert_eq!(next_visible(Page::System, &shown), Some(Page::Library));
        assert_eq!(previous_visible(Page::Calendar, &shown), Some(Page::Music));
        assert_eq!(next_visible(Page::Focus, &shown), Some(Page::Home));
        assert_eq!(previous_visible(Page::Home, &shown), Some(Page::Focus));
        // The list in Settings has the same order, and every page has its place.
        assert_eq!(SWIPE_ORDER.map(page_id), glance_core::settings::PAGE_IDS);
        let mut seen = SWIPE_ORDER.map(page_index);
        seen.sort_unstable();
        assert!(seen.into_iter().eq(0..PAGE_COUNT as i32));
        for index in 0..PAGE_COUNT {
            assert_eq!(dot_index(page_from_index(index)), index);
        }
    }

    #[test]
    fn a_page_turns_over_the_seam_the_short_way() {
        let ui = crate::test_platform::test_ui();
        // From Home back to the last page, let go a third of the way.
        ui.set_page_drag(-0.3);
        ui.set_page_dragging(true);
        ui.invoke_page_settle(9.0, 0.0);
        let position = ui.get_page_position();
        assert!((position - 9.7).abs() < 0.05, "{position}");
        std::thread::sleep(Duration::from_millis(900));
        slint::platform::update_timers_and_animations();
        assert!((ui.get_page_position() - 9.0).abs() < 0.001);
    }

    #[test]
    fn pages_cycle_when_left_alone_and_return_to_a_pinned_one() {
        let ui = crate::test_platform::test_ui();
        let options = Options {
            at: Some("2026-12-16T12:09:00Z".parse().unwrap()),
            ..Options::default()
        };
        let runtime = attach(&ui, &options).unwrap();
        let mut state = runtime._state.borrow_mut();
        // As if everything happened a minute ago.
        let long_ago = |state: &mut AppState| {
            state.touched_ms = mono_ms(state) - 60_000.0;
            state.page_since_ms = state.touched_ms;
            state.cycle_page = state.page;
        };
        long_ago(&mut state);
        idle_tick(&ui, &mut state);
        assert_eq!(state.page, Page::Music);
        idle_tick(&ui, &mut state);
        assert_eq!(state.page, Page::Music, "it stays its time");

        long_ago(&mut state);
        state.touched_ms = mono_ms(&state) - 5_000.0;
        idle_tick(&ui, &mut state);
        assert_eq!(state.page, Page::Music, "a touch holds the page");

        long_ago(&mut state);
        ui.set_server_open(true);
        idle_tick(&ui, &mut state);
        assert_eq!(state.page, Page::Music, "so does an open screen");
        ui.set_server_open(false);

        long_ago(&mut state);
        state.pinned = Some(Page::Ship);
        idle_tick(&ui, &mut state);
        assert_eq!(state.page, Page::Ship);
        long_ago(&mut state);
        idle_tick(&ui, &mut state);
        assert_eq!(state.page, Page::Ship);

        long_ago(&mut state);
        state.pinned = None;
        state.idle.cycle_pages = false;
        idle_tick(&ui, &mut state);
        assert_eq!(state.page, Page::Ship);

        // A double tap holds the page, and the next one lets it go.
        state.idle.cycle_pages = true;
        page_tapped(&ui, &mut state, 300.0, 200.0);
        assert!(!ui.get_page_locked(), "one tap does nothing");
        page_tapped(&ui, &mut state, 306.0, 204.0);
        assert!(ui.get_page_locked());
        long_ago(&mut state);
        idle_tick(&ui, &mut state);
        assert_eq!(state.page, Page::Ship);
        page_tapped(&ui, &mut state, 100.0, 200.0);
        page_tapped(&ui, &mut state, 500.0, 200.0);
        assert!(ui.get_page_locked(), "taps far apart are two taps");
        page_tapped(&ui, &mut state, 500.0, 200.0);
        assert!(!ui.get_page_locked());
        long_ago(&mut state);
        idle_tick(&ui, &mut state);
        assert_eq!(state.page, Page::System);
    }

    #[test]
    fn another_song_turns_to_music_unless_the_phone_is_in_use() {
        let ui = crate::test_platform::test_ui();
        let options = Options {
            at: Some("2026-12-16T12:09:00Z".parse().unwrap()),
            ..Options::default()
        };
        let runtime = attach(&ui, &options).unwrap();
        let mut state = runtime._state.borrow_mut();
        let song = |title: &str, playing| crate::server_model::MediaData {
            title: (!title.is_empty()).then(|| title.to_owned()),
            playing,
            ..Default::default()
        };
        // Back on World, last touched a minute ago, then this is heard.
        let hear = |state: &mut AppState, media: Option<crate::server_model::MediaData>| {
            set_page_now(&ui, state, Page::World);
            state.touched_ms = mono_ms(state) - 60_000.0;
            follow_song(&ui, state, media.as_ref());
            state.page == Page::Music
        };
        assert!(!hear(&mut state, None));
        assert!(!hear(&mut state, Some(song("A", true))), "already playing");
        assert!(!hear(&mut state, Some(song("A", true))));
        assert!(hear(&mut state, Some(song("B", true))));
        assert!(!hear(&mut state, Some(song("B", false))), "paused");
        assert!(!hear(&mut state, None), "computer away");
        assert!(!hear(&mut state, Some(song("B", true))), "and back");
        assert!(!hear(&mut state, Some(song("C", false))));
        assert!(hear(&mut state, Some(song("C", true))), "once it plays");
        assert!(!hear(&mut state, Some(song("", false))));
        assert!(hear(&mut state, Some(song("C", true))), "after silence");

        // An open screen and a finger on the phone hold it back, for a while.
        ui.set_server_open(true);
        assert!(!hear(&mut state, Some(song("D", true))));
        ui.set_server_open(false);
        state.touched_ms = mono_ms(&state);
        follow_song(&ui, &mut state, Some(&song("D", true)));
        assert_eq!(state.page, Page::World);
        assert!(hear(&mut state, Some(song("D", true))));
        state.lock_clock = true;
        assert!(!hear(&mut state, Some(song("E", true))));
        state.lock_clock = false;
        state.song.due_until = Some(mono_ms(&state) - 1.0);
        assert!(!hear(&mut state, Some(song("E", true))), "old news");

        state.page_locked = true;
        assert!(!hear(&mut state, Some(song("F", true))));
        state.page_locked = false;
        assert!(!hear(&mut state, Some(song("F", true))));
        state.idle.follow_music = false;
        assert!(!hear(&mut state, Some(song("G", true))));
        state.idle.follow_music = true;
        state.hidden_pages[dot_index(Page::Music)] = true;
        assert!(!hear(&mut state, Some(song("H", true))));
    }

    #[test]
    fn a_flick_turns_the_page_and_a_flick_back_keeps_it() {
        let hidden = [false; PAGE_COUNT];
        let target = |dx, speed| release_target(Page::Calendar, dx, speed, 100.0, &hidden);
        assert_eq!(target(-30.0, -0.5), Some(Page::World));
        assert_eq!(target(30.0, 0.5), Some(Page::Music));
        assert_eq!(target(-30.0, 0.0), None);
        assert_eq!(target(-150.0, 0.0), Some(Page::World));
        assert_eq!(target(-150.0, 0.5), None);
        assert_eq!(
            release_target(Page::Home, 30.0, 0.5, 100.0, &hidden),
            Some(Page::Focus)
        );
    }

    #[test]
    fn speed_follows_the_last_moves_and_a_resting_finger_has_none() {
        let mut speed = Speed::new(0.0, 0.0);
        speed.moved(-16.0, 16.0);
        speed.moved(-32.0, 32.0);
        assert!((speed.at_release(40.0) + 0.91).abs() < 0.01);
        // Lifting repeats the last place, which is not a stop.
        speed.moved(-32.0, 45.0);
        assert!(speed.at_release(45.0) < -0.9);
        assert!(speed.at_release(90.0).abs() < f32::EPSILON);
        speed.moved(-20.0, 48.0);
        assert!(speed.at_release(48.0) > 0.0, "turned around");
    }

    #[test]
    fn a_released_page_keeps_its_speed_settles_and_can_be_caught() {
        let ui = crate::test_platform::test_ui();
        ui.set_page_drag(1.4);
        ui.set_page_dragging(true);
        ui.invoke_page_settle(2.0, 2.0);
        assert!((ui.get_page_position() - 1.4).abs() < 0.05);
        let mut before = 1.4;
        for _ in 0..12 {
            std::thread::sleep(Duration::from_millis(20));
            slint::platform::update_timers_and_animations();
            let now = ui.get_page_position();
            assert!(now >= before && now <= 2.0, "{before} then {now}");
            before = now;
        }
        // Caught and let go on the way: no jump.
        ui.invoke_page_settle(1.0, 0.0);
        assert!((ui.get_page_position() - before).abs() < 0.05);
        std::thread::sleep(Duration::from_millis(700));
        slint::platform::update_timers_and_animations();
        assert!((ui.get_page_position() - 1.0).abs() < 0.001);
    }

    #[test]
    fn drag_page_position_tracks_and_a_single_page_resists() {
        assert!((drag_page_position(2.0, -400.0, 800.0, 11) - 2.5).abs() < 1e-5);
        assert!((drag_page_position(0.0, 80.0, 800.0, 10) + 0.1).abs() < 1e-5);
        assert!((drag_page_position(0.0, 80.0, 800.0, 1) - (-0.055 / 1.055)).abs() < 1e-5);
        assert!((drag_page_position(0.0, -80.0, 800.0, 1) - (0.055 / 1.055)).abs() < 1e-5);
        // Twice as far gives less than twice as much.
        assert!(drag_page_position(0.0, 160.0, 800.0, 1) > -2.0 * 0.055 / 1.055);
        assert!((drag_page_position(1.0, 0.0, 0.0, 10) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn hidden_pages_are_skipped_and_get_no_slot() {
        let mut hidden = [false; PAGE_COUNT];
        hidden[2] = true; // World
        assert_eq!(next_visible(Page::Calendar, &hidden), Some(Page::Claude));
        assert_eq!(
            previous_visible(Page::Claude, &hidden),
            Some(Page::Calendar)
        );
        hidden[1] = true; // Calendar
        assert_eq!(next_visible(Page::Music, &hidden), Some(Page::Claude));
        assert_eq!(previous_visible(Page::Claude, &hidden), Some(Page::Music));
        let slots = page_slots(&hidden);
        assert_eq!(slots[0], 0);
        assert_eq!(slots[1], -1000);
        assert_eq!(slots[2], -1000);
        assert_eq!(slots[5], 1);
        assert_eq!(slots[3], 2);
        assert_eq!(slots[9], 5);
        assert_eq!(slots[8], 7);
        assert_eq!(visible_count(&hidden), 8);
        assert_eq!(
            swipe_target(Page::Home, -500.0, 100.0, &hidden),
            Some(Page::Music)
        );
        assert_eq!(
            swipe_target(Page::Home, 500.0, 100.0, &hidden),
            Some(Page::Focus)
        );

        // Only Home is left.
        let mut all = [true; PAGE_COUNT];
        all[0] = false;
        assert_eq!(next_visible(Page::Home, &all), None);
        assert_eq!(previous_visible(Page::Home, &all), None);
        assert_eq!(page_slots(&all)[0], 0);
        assert_eq!(visible_count(&all), 1);
        assert_eq!(page_from_index(0), Page::Home);
        assert_eq!(page_from_index(9), Page::Library);
    }
}
