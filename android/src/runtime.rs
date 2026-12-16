//! Runtime wiring: applies core models to Slint properties and handles pointer gestures.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use glance_core::Timestamp;
use glance_core::clock::{ClockError, ClockModel, ClockOptions};
use glance_core::world::{City, WorldError, WorldModel};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::GlanceApp;
use crate::cli::{Options, Page};
use crate::model::{clock_parts, home_view, world_view};
use crate::sample;
use crate::timer::MinuteTimer;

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
        decision: Decision,
    },
}

struct AppState {
    fixed: bool,
    instant: Timestamp,
    world_options: ClockOptions,
    cities: Vec<City>,
    offset_minutes: i32,
    page: Page,
    selected_city: Option<usize>,
    dial_rotation: f32,
    highlighted_dot: i32,
    gesture: Gesture,
}

/// Keeps the minute timer and shared state alive while the UI runs.
pub struct AppRuntime {
    _state: Rc<RefCell<AppState>>,
    _timer: Option<Rc<MinuteTimer>>,
}

#[cfg(target_os = "android")]
fn open_app_drawer() {
    if let Ok(vm) = jni::JavaVM::singleton()
        && let Err(error) = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
            env.call_static_method(
                jni::jni_str!("dev/duhbinci/glance/GlanceActivity"),
                jni::jni_str!("openAppDrawer"),
                jni::jni_sig!("()V"),
                &[],
            )?;
            Ok(())
        })
    {
        eprintln!("Glance: app drawer failed: {error}");
    }
}

#[cfg(not(target_os = "android"))]
fn open_app_drawer() {}

#[derive(Clone, Copy, Debug, Default)]
struct Geometry {
    dial_cx: f32,
    dial_cy: f32,
    dial_hit: f32,
    swipe_decide: f32,
    swipe_commit: f32,
    drag_threshold: f32,
    swipe_up_start: f32,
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
    }
}

fn page_index(page: Page) -> i32 {
    match page {
        Page::Home => 0,
        Page::World => 1,
    }
}

fn distance_squared(x: f32, y: f32, cx: f32, cy: f32) -> f32 {
    let dx = x - cx;
    let dy = y - cy;
    dx * dx + dy * dy
}

fn shown_world_instant(state: &AppState) -> Timestamp {
    let shift = i64::from(state.offset_minutes) * 60;
    Timestamp::from_second(state.instant.as_second().saturating_add(shift)).unwrap_or(state.instant)
}

fn world_model(state: &AppState) -> Result<WorldModel, WorldError> {
    WorldModel::from_instant(
        state.instant,
        sample::HOME_ZONE,
        &state.cities,
        state.world_options,
        state.offset_minutes,
    )
}

fn home_clock(state: &AppState) -> Result<ClockModel, ClockError> {
    ClockModel::from_instant(
        state.instant,
        sample::HOME_ZONE,
        ClockOptions {
            twelve_hour: true,
            nepali_digits: true,
        },
    )
}

fn world_clock(state: &AppState) -> Result<ClockModel, ClockError> {
    let instant = shown_world_instant(state);
    let zone = state
        .selected_city
        .and_then(|index| state.cities.get(index))
        .map_or(sample::HOME_ZONE, |city| city.zone.as_str());
    ClockModel::from_instant(instant, zone, state.world_options)
}

fn hub_time(state: &AppState) -> Result<String, ClockError> {
    let home = ClockModel::from_instant(
        shown_world_instant(state),
        sample::HOME_ZONE,
        state.world_options,
    )?;
    let parts = clock_parts(&home);
    Ok(format!("{}:{}", parts.hh, parts.mm))
}

fn refresh_all(ui: &GlanceApp, state: &AppState) {
    if let Ok(clock) = home_clock(state) {
        let view = home_view(&clock, sample::home_meta());
        ui.set_home_hh(view.hh);
        ui.set_home_mm(view.mm);
        ui.set_home_weekday(view.weekday);
        ui.set_home_day(view.day);
        ui.set_home_month_year(view.month_year);
        ui.set_home_np_day(view.np_day);
        ui.set_home_np_month_year(view.np_month_year);
        ui.set_home_temp(view.temp);
        ui.set_home_cond(view.cond);
        ui.set_home_mood(view.mood);
        ui.set_home_detail(view.detail);
        ui.set_home_phase(slint::SharedString::from(clock.phase.as_str()));
    }
    if let (Ok(world), Ok(clock), Ok(hub)) =
        (world_model(state), world_clock(state), hub_time(state))
    {
        let view = world_view(
            &clock,
            &world,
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
        ui.set_world_phase(slint::SharedString::from(clock.phase.as_str()));
    }
    ui.set_page_index(page_index(state.page));
    ui.set_highlighted_dot(state.highlighted_dot);
}

fn rest_rotation(selected: Option<usize>) -> f32 {
    match selected.and_then(sample::city_meta) {
        Some(meta) => (-meta.bearing).rem_euclid(360.0),
        None => 0.0,
    }
}

fn wrap_180(angle: f32) -> f32 {
    ((angle % 360.0) + 540.0) % 360.0 - 180.0
}

fn nearest_city(rotation: f32, count: usize, current: Option<usize>) -> Option<usize> {
    let mut best: Option<usize> = None;
    let mut best_distance = f32::MAX;
    for index in 0..count {
        let bearing = sample::city_meta(index).map_or(0.0, |meta| meta.bearing);
        let distance = wrap_180(bearing + rotation).abs();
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
    state.dial_rotation = rest_rotation(selected);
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
    let labels = crate::model::dial_labels(&world, state.dial_rotation, state.selected_city);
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
    let cities = sample::sample_cities(options.city_count);
    ClockModel::from_instant(instant, sample::HOME_ZONE, home_options)?;
    WorldModel::from_instant(
        instant,
        sample::HOME_ZONE,
        &cities,
        world_options,
        options.offset_minutes,
    )?;

    ui.set_extra_inset_left(options.insets.left);
    ui.set_extra_inset_right(options.insets.right);

    let state = Rc::new(RefCell::new(AppState {
        fixed: options.at.is_some(),
        instant,
        world_options,
        cities,
        offset_minutes: options.offset_minutes,
        page: options.page,
        selected_city: None,
        dial_rotation: 0.0,
        highlighted_dot: page_index(options.page),
        gesture: Gesture::None,
    }));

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

    Ok(AppRuntime {
        _state: state,
        _timer: timer,
    })
}

fn handle_down(ui: &GlanceApp, state: &mut AppState, x: f32, y: f32) {
    let g = geometry(ui);
    state.gesture = Gesture::None;
    state.highlighted_dot = page_index(state.page);
    ui.set_highlighted_dot(state.highlighted_dot);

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
                let nearest = nearest_city(rotation, state.cities.len(), state.selected_city);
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
                let target = match state.page {
                    Page::Home if dx <= -g.swipe_commit => Some(Page::World),
                    Page::World if dx >= g.swipe_commit => Some(Page::Home),
                    _ => None,
                };
                state.highlighted_dot = target.map_or(page_index(state.page), page_index);
                ui.set_highlighted_dot(state.highlighted_dot);
            }
            state.gesture = Gesture::Swipe {
                start_x,
                start_y,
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
                    nearest_city(state.dial_rotation, state.cities.len(), state.selected_city)
                        .map(|index| rest_rotation(Some(index)))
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
            decision,
        } => {
            let dx = x - start_x;
            let dy = y - start_y;
            if decision != Decision::Horizontal
                && start_y >= g.swipe_up_start
                && dy <= -g.swipe_commit
            {
                open_app_drawer();
            }
            if decision == Decision::Horizontal {
                let target = match state.page {
                    Page::Home if dx <= -g.swipe_commit => Some(Page::World),
                    Page::World if dx >= g.swipe_commit => Some(Page::Home),
                    _ => None,
                };
                if let Some(page) = target {
                    state.page = page;
                }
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
    }

    #[test]
    fn wrap_180_keeps_shortest_angle() {
        assert_eq!(wrap_180(190.0), -170.0);
        assert_eq!(wrap_180(-190.0), 170.0);
        assert_eq!(wrap_180(360.0), 0.0);
    }

    #[test]
    fn nearest_city_finds_city_under_pointer() {
        let selected = nearest_city(50.0, 6, Some(0));
        assert_eq!(selected, Some(0));
    }
}
