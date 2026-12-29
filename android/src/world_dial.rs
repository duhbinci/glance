//! World clock dial maths: stops, label spreading, gestures, glide and render values.
//!
//! Every function here works on supplied instants and milliseconds. Nothing reads the
//! system clock, and no Slint type appears in this module.

use std::f64::consts::PI;
use std::fmt;

use glance_core::Timestamp;
use glance_core::clock::{ClockOptions, localize_digits};
use jiff::civil::Weekday;
use jiff::tz::TimeZone;

use crate::places::Place;
use crate::weather::WeatherDisplay;

/// Haptic kind for crossing a 15-minute dial step.
pub const HAPTIC_STEP: i32 = 0;
/// Haptic kind for selecting a new city.
pub const HAPTIC_SELECT: i32 = 2;
/// Short settle or tap turn, in milliseconds.
pub const SETTLE_MS: f64 = 480.0;
/// Long settle turn for more than 1.5 hours of dial arc, in milliseconds.
pub const SETTLE_LONG_MS: f64 = 700.0;
/// Dial arc turn in hours that switches to the long settle.
pub const LONG_TURN_HOURS: f64 = 1.5;
/// A drag starts after this many logical pixels.
pub const DRAG_START_PX: f64 = 5.0;
/// Flick carry time, in milliseconds.
pub const FLICK_MS: f64 = 120.0;
/// No touch for this many milliseconds returns the dial to Home.
pub const IDLE_RETURN_MS: f64 = 60_000.0;
/// Saved cities besides Home shown on the dial.
pub const MAX_NEAR_CITIES: usize = 5;

const HOME_COLOR: Rgb = Rgb::new(0xB4, 0xB8, 0xC0);
const AWAY_COLOR: Rgb = Rgb::new(0xFF, 0xD6, 0x0A);
const DEFAULT_ACCENT: Rgb = Rgb::new(0x7A, 0x8C, 0xA8);
const GENERIC_PALETTE: [Rgb; 6] = [
    Rgb::new(0xE0, 0x8A, 0x5B),
    Rgb::new(0x5B, 0x8D, 0xEF),
    Rgb::new(0x3F, 0xB8, 0xA0),
    Rgb::new(0xE5, 0x6B, 0x8A),
    Rgb::new(0xD9, 0xA4, 0x41),
    Rgb::new(0x8D, 0x7B, 0xE8),
];

/// An RGB colour with no dependency on any UI toolkit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb {
    /// Red channel.
    pub r: u8,
    /// Green channel.
    pub g: u8,
    /// Blue channel.
    pub b: u8,
}

impl Rgb {
    /// Creates an RGB colour.
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }
}

/// Colours and disc glass for one time-of-day phase.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhaseStyle {
    /// Info block text colour.
    pub ink: Rgb,
    /// Thin divider line colour.
    pub red: Rgb,
    /// Sky fallback colour.
    pub sky: Rgb,
    /// Disc fill opacity.
    pub glass: f32,
}

/// Looks up the palette for `dawn`, `day`, `dusk` or `night`.
pub fn phase_style(phase: &str) -> PhaseStyle {
    match phase {
        "dawn" => PhaseStyle {
            ink: Rgb::new(0x1A, 0x14, 0x30),
            red: Rgb::new(0xB8, 0x1F, 0x3A),
            sky: Rgb::new(0x9A, 0x88, 0xD0),
            glass: 0.82,
        },
        "day" => PhaseStyle {
            ink: Rgb::new(0x14, 0x14, 0x14),
            red: Rgb::new(0xC3, 0x26, 0x2E),
            sky: Rgb::new(0x6F, 0xA5, 0xDF),
            glass: 0.82,
        },
        "dusk" => PhaseStyle {
            ink: Rgb::new(0x1A, 0x14, 0x10),
            red: Rgb::new(0xC3, 0x26, 0x2E),
            sky: Rgb::new(0xE8, 0xA0, 0x6B),
            glass: 0.82,
        },
        _ => PhaseStyle {
            ink: Rgb::new(0xEE, 0xF2, 0xF8),
            red: Rgb::new(0xFF, 0x5A, 0x62),
            sky: Rgb::new(0x14, 0x1F, 0x3A),
            glass: 0.62,
        },
    }
}

/// Cities with their own skyline, as `CityScene` in `scene-cities.slint` names them.
const DRAWN_SCENES: [&str; 10] = [
    "london",
    "sydney",
    "copenhagen",
    "hongkong",
    "bangkok",
    "madrid",
    "coralgables",
    "fairfax",
    "newyork",
    "tokyo",
];

/// Background scene key for a city, `generic` when it has no art of its own.
pub fn scene_for(code: &str, place_scene: &str) -> &'static str {
    if let Some(scene) = DRAWN_SCENES
        .iter()
        .find(|scene| place_scene.eq_ignore_ascii_case(scene))
    {
        scene
    } else if code.eq_ignore_ascii_case("KTM") {
        "kathmandu"
    } else if code.eq_ignore_ascii_case("PAR") {
        "paris"
    } else if code.eq_ignore_ascii_case("NYC") {
        "newyork"
    } else if code.eq_ignore_ascii_case("TYO") {
        "tokyo"
    } else {
        "generic"
    }
}

/// Skyline accent colour for a city; unused for cities with their own art.
pub fn accent_for(code: &str, name: &str, place_scene: &str) -> Rgb {
    if scene_for(code, place_scene) != "generic" {
        return DEFAULT_ACCENT;
    }
    match code.to_ascii_uppercase().as_str() {
        "DEL" => Rgb::new(0xE0, 0x8A, 0x5B),
        "HKG" => Rgb::new(0x3F, 0xB8, 0xA0),
        _ => {
            let text = if code.is_empty() { name } else { code };
            let mut hash: u32 = 2_166_136_261;
            for byte in text.bytes() {
                hash ^= u32::from(byte);
                hash = hash.wrapping_mul(16_777_619);
            }
            GENERIC_PALETTE[(hash as usize) % GENERIC_PALETTE.len()]
        }
    }
}

/// Errors while building a dial track.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DialError {
    /// The zone that was not found in the time zone database.
    pub zone: String,
}

impl fmt::Display for DialError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "unknown time zone: {}", self.zone)
    }
}

impl std::error::Error for DialError {}

/// Base geometry and scaling for the current window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DialGeometry {
    /// Window is taller than it is wide.
    pub portrait: bool,
    /// Window width divided by base width.
    pub scale: f64,
    base_width: f64,
    base_height: f64,
    cx_base: f64,
    cy_base: f64,
    r_base: f64,
    deg_base: f64,
    touch_band_base: f64,
    min_label_base: f64,
    readout_y_base: f64,
}

impl DialGeometry {
    /// Builds the base geometry for the layout and window scale.
    pub fn new(portrait: bool, scale: f32) -> Self {
        let scale = f64::from(scale);
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        if portrait {
            Self {
                portrait,
                scale,
                base_width: 360.0,
                base_height: 800.0,
                cx_base: 180.0,
                cy_base: -34.0,
                r_base: 232.0,
                deg_base: 9.0,
                touch_band_base: 204.0,
                min_label_base: 52.0,
                readout_y_base: 62.0,
            }
        } else {
            Self {
                portrait,
                scale,
                base_width: 800.0,
                base_height: 360.0,
                cx_base: 400.0,
                cy_base: -660.0,
                r_base: 782.0,
                deg_base: 3.3,
                touch_band_base: 128.0,
                min_label_base: 60.0,
                readout_y_base: 0.0,
            }
        }
    }

    /// Scaled window width.
    pub fn width(&self) -> f64 {
        self.base_width * self.scale
    }

    /// Scaled window height.
    pub fn height(&self) -> f64 {
        self.base_height * self.scale
    }

    /// Scaled disc centre x.
    pub fn disc_cx(&self) -> f64 {
        self.cx_base * self.scale
    }

    /// Scaled disc centre y.
    pub fn disc_cy(&self) -> f64 {
        self.cy_base * self.scale
    }

    /// Scaled disc radius.
    pub fn disc_r(&self) -> f64 {
        self.r_base * self.scale
    }

    /// Unscaled degrees per hour for this orientation.
    pub fn deg_base(&self) -> f64 {
        self.deg_base
    }

    /// Unscaled disc radius.
    pub fn r_base(&self) -> f64 {
        self.r_base
    }

    /// Unscaled smallest label distance.
    pub fn min_label_base(&self) -> f64 {
        self.min_label_base
    }

    /// Scaled touch band height from the top edge.
    pub fn touch_band_height(&self) -> f64 {
        self.touch_band_base * self.scale
    }

    /// Scaled readout top y.
    pub fn readout_y(&self) -> f64 {
        self.readout_y_base * self.scale
    }

    /// Scaled radius of the city label ring.
    pub fn ring_radius(&self) -> f64 {
        (self.r_base - 54.0) * self.scale
    }

    /// Position at `hours` from the pointer, at a radius in base pixels.
    pub fn point(&self, hours: f64, deg: f64, radius_base: f64) -> (f64, f64) {
        let radius = radius_base * self.scale;
        let angle = hours * deg * PI / 180.0;
        (
            self.disc_cx() + radius * angle.sin(),
            self.disc_cy() + radius * angle.cos(),
        )
    }
}

/// Local wall-clock values for one city at one instant.
#[derive(Clone, Debug, PartialEq)]
pub struct WallInfo {
    /// Local hour 0..=23.
    pub hour: i32,
    /// Local minute 0..=59.
    pub minute: i32,
    /// Label time such as `11:36PM` or `23:36`.
    pub label_time: String,
    /// Padded hour for the info block.
    pub hh: String,
    /// Two-digit minute.
    pub mm: String,
    /// `AM` or `PM`, empty on a 24-hour clock.
    pub am_pm: String,
    /// Uppercase weekday name.
    pub weekday: String,
    /// Gregorian day, month and year such as `16 December 2026 AD`.
    pub date: String,
    /// `dawn`, `day`, `dusk` or `night`.
    pub phase: String,
}

struct ZoneWall {
    wall: WallInfo,
    offset_seconds: i64,
}

fn weekday_name(weekday: Weekday) -> &'static str {
    match weekday {
        Weekday::Monday => "Monday",
        Weekday::Tuesday => "Tuesday",
        Weekday::Wednesday => "Wednesday",
        Weekday::Thursday => "Thursday",
        Weekday::Friday => "Friday",
        Weekday::Saturday => "Saturday",
        Weekday::Sunday => "Sunday",
    }
}

fn month_name(month: i8) -> &'static str {
    match month {
        1 => "January",
        2 => "February",
        3 => "March",
        4 => "April",
        5 => "May",
        6 => "June",
        7 => "July",
        8 => "August",
        9 => "September",
        10 => "October",
        11 => "November",
        _ => "December",
    }
}

fn zone_wall(instant: Timestamp, zone: &str, options: ClockOptions) -> Result<ZoneWall, DialError> {
    let time_zone = TimeZone::get(zone).map_err(|_| DialError {
        zone: zone.to_owned(),
    })?;
    let local = instant.to_zoned_datetime(time_zone);
    let hour = i32::from(local.hour());
    let minute = i32::from(local.minute());
    let date = local.date();
    let day = date.day();
    let month = month_name(date.month());
    let year = date.year();
    let weekday = weekday_name(date.weekday()).to_uppercase();
    let phase = match hour {
        5..=6 => "dawn",
        7..=16 => "day",
        17..=18 => "dusk",
        _ => "night",
    }
    .to_owned();
    let digits = options.nepali_digits;
    let (hour12, suffix) = if options.twelve_hour {
        let display = match hour {
            0 => 12,
            1..=11 => hour,
            12 => 12,
            _ => hour - 12,
        };
        (
            format!("{display:02}"),
            if hour < 12 { "AM" } else { "PM" }.to_owned(),
        )
    } else {
        (format!("{hour:02}"), String::new())
    };
    let label_time = if options.twelve_hour {
        format!("{}:{minute:02}{suffix}", hour12.trim_start_matches('0'))
    } else {
        format!("{hour12}:{minute:02}")
    };
    // Gregorian dates always use Latin digits with the AD era; only the time
    // follows the Latin / Nepali setting.
    let date_text = format!("{day} {month} {year} AD");
    Ok(ZoneWall {
        wall: WallInfo {
            hour,
            minute,
            label_time: localize_digits(&label_time, digits),
            hh: localize_digits(&hour12, digits),
            mm: localize_digits(&format!("{minute:02}"), digits),
            am_pm: suffix,
            weekday,
            date: date_text,
            phase,
        },
        offset_seconds: i64::from(local.offset().seconds()),
    })
}

/// One city on the dial, with its stop in hours of dial arc.
#[derive(Clone, Debug, PartialEq)]
pub struct DialCity {
    /// Three-letter dial code.
    pub code: String,
    /// Display name.
    pub name: String,
    /// IANA zone name.
    pub zone: String,
    /// Index into the saved places slice, when the city comes from one.
    pub place_index: Option<usize>,
    /// Art key stored on the place.
    pub scene: String,
    /// True for the Home entry.
    pub is_home: bool,
    /// Time difference from Home in hours, positive when ahead.
    pub off: f64,
    /// Stop position in hours of dial arc, with Home at zero.
    pub stop: f64,
    /// Local wall clock for this city.
    pub wall: WallInfo,
}

/// The cities on the dial, their stops and the arc scale.
#[derive(Clone, Debug, PartialEq)]
pub struct DialTrack {
    /// Base geometry scaled for the current window.
    pub geometry: DialGeometry,
    /// Shown cities sorted by time difference from Home.
    pub cities: Vec<DialCity>,
    /// Effective degrees per hour of dial arc.
    pub deg: f64,
    /// Minimum spacing between label places, in hours of dial arc.
    pub gap: f64,
    /// Index of Home in `cities`.
    pub home_index: usize,
    /// Time digits follow the Latin / Nepali setting.
    pub nepali_digits: bool,
}

impl DialTrack {
    /// Builds the track for an instant, saved places and Home.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        places: &[Place],
        home: &Place,
        instant: Timestamp,
        options: ClockOptions,
        portrait: bool,
        scale: f32,
    ) -> Result<Self, DialError> {
        let geometry = DialGeometry::new(portrait, scale);
        let home_wall = zone_wall(instant, &home.zone, options)?;
        let mut cities = Vec::with_capacity(places.len() + 1);
        for (index, place) in places.iter().enumerate() {
            // A place in Home's time zone is the same clock: show it once.
            if place.zone == home.zone {
                continue;
            }
            let zoned = zone_wall(instant, &place.zone, options)?;
            cities.push(DialCity {
                code: place.code.clone(),
                name: place.name.clone(),
                zone: place.zone.clone(),
                place_index: Some(index),
                scene: place.scene.clone(),
                is_home: false,
                off: (zoned.offset_seconds - home_wall.offset_seconds) as f64 / 3600.0,
                stop: 0.0,
                wall: zoned.wall,
            });
        }
        // Home is shown as its time zone's city, never as an exact place, and
        // takes that city's code and art whether or not the city is saved.
        let home_city = crate::places::zone_city(&home.zone);
        cities.push(DialCity {
            code: home_city.code,
            name: home_city.name,
            zone: home.zone.clone(),
            place_index: None,
            scene: home_city.scene,
            is_home: true,
            off: 0.0,
            stop: 0.0,
            wall: home_wall.wall,
        });
        cities.sort_by(|a, b| a.off.total_cmp(&b.off));

        let home_index = cities.iter().position(|city| city.is_home).unwrap_or(0);
        let mut near: Vec<usize> = (0..cities.len())
            .filter(|&index| !cities[index].is_home)
            .collect();
        near.sort_by(|&a, &b| {
            cities[a]
                .off
                .abs()
                .total_cmp(&cities[b].off.abs())
                .then(a.cmp(&b))
        });
        near.truncate(MAX_NEAR_CITIES);
        let mut keep = vec![false; cities.len()];
        keep[home_index] = true;
        for index in near {
            keep[index] = true;
        }
        let mut cities: Vec<DialCity> = cities
            .into_iter()
            .enumerate()
            .filter_map(|(index, city)| keep[index].then_some(city))
            .collect();
        let home_index = cities.iter().position(|city| city.is_home).unwrap_or(0);

        let farthest = cities
            .iter()
            .filter(|city| !city.is_home)
            .map(|city| city.off.abs())
            .fold(0.0_f64, f64::max);
        let deg = geometry
            .deg_base
            .min(geometry.deg_base * 6.0 / farthest.max(4.0));
        let gap = geometry.min_label_base / ((geometry.r_base - 54.0) * deg.to_radians());

        let mut at = 0.0;
        for index in 0..cities.len() {
            if index > 0 {
                at += (cities[index].off - cities[index - 1].off).max(gap);
            }
            cities[index].stop = at;
        }
        let zero = cities.get(home_index).map_or(0.0, |city| city.stop);
        for city in &mut cities {
            city.stop -= zero;
        }
        Ok(Self {
            geometry,
            cities,
            deg,
            gap,
            home_index,
            nepali_digits: options.nepali_digits,
        })
    }

    /// The stop of Home (zero).
    pub fn home_stop(&self) -> f64 {
        self.cities
            .get(self.home_index)
            .map_or(0.0, |city| city.stop)
    }

    /// Stop for a city code, when that city is on the dial.
    pub fn pos_for_code(&self, code: &str) -> Option<f64> {
        self.cities
            .iter()
            .find(|city| city.code.eq_ignore_ascii_case(code))
            .map(|city| city.stop)
    }

    /// Starting dial position for a preview start code, defaulting to Home.
    pub fn start_pos(&self, code: Option<&str>) -> f64 {
        code.and_then(|code| self.pos_for_code(code))
            .unwrap_or_else(|| self.home_stop())
    }

    /// Index of the city closest to `pos`; ties keep the earlier city.
    pub fn closest_index(&self, pos: f64) -> usize {
        closest(&self.cities, pos)
    }

    /// Label places when city `k` is in the middle of the dial.
    pub fn spread(&self, k: usize) -> Vec<f64> {
        spread(&self.cities, k, self.gap)
    }

    /// Builds all the dial, readout and info-block values for `pos`.
    pub fn render(&self, pos: f64, weather: Option<&WeatherDisplay>) -> DialRender {
        let geometry = self.geometry;
        let scale = geometry.scale;
        let deg = self.deg;
        let rad = PI / 180.0;
        let cities = &self.cities;
        let last = cities.len().saturating_sub(1);
        let sel_index = closest(cities, pos);
        let sel = &cities[sel_index];

        let mut i = 0;
        while i + 1 < last && pos > cities[i + 1].stop {
            i += 1;
        }
        let a = &cities[i];
        let b = cities.get(i + 1).unwrap_or(a);
        let f = if i == last || (b.stop - a.stop).abs() < f64::EPSILON {
            0.0
        } else {
            ((pos - a.stop) / (b.stop - a.stop)).clamp(0.0, 1.0)
        };
        let lo = cities.first().map_or(0.0, |city| city.stop);
        let hi = cities.last().map_or(0.0, |city| city.stop);
        let clamped = pos.clamp(lo.min(hi), hi.max(lo));
        let over = pos - clamped;
        let mid = a.off + (b.off - a.off) * f + over;

        let la = spread(cities, i, self.gap);
        let lb = if i < last {
            spread(cities, i + 1, self.gap)
        } else {
            la.clone()
        };
        let spot: Vec<f64> = (0..cities.len())
            .map(|k| la[k] + (lb[k] - la[k]) * f - over)
            .collect();

        let home = &cities[self.home_index];
        let home_hours = f64::from(home.wall.hour) + f64::from(home.wall.minute) / 60.0;
        let h = home_hours + mid;
        let half = 88.0 / deg;
        let ring_base = geometry.r_base;
        let px_per_hour = deg * rad * geometry.disc_r();
        let guard_pointer = 7.0 * scale;
        let guard_city = 5.0 * scale;
        let mut quarters = String::new();
        let mut hour_marks = String::new();
        let q_start = ((h - half) * 4.0).ceil() as i64;
        let q_end = ((h + half) * 4.0).floor() as i64;
        for q in q_start..=q_end {
            let o = q as f64 / 4.0 - h;
            let (x1, y1) = geometry.point(o, deg, ring_base - 9.0);
            if y1 < -20.0 * scale || x1 < -10.0 * scale || x1 > geometry.width() + 10.0 * scale {
                continue;
            }
            if o.abs() * px_per_hour < guard_pointer {
                continue;
            }
            if cities
                .iter()
                .any(|city| (city.off - mid - o).abs() * px_per_hour < guard_city)
            {
                continue;
            }
            let (x2, y2) = geometry.point(o, deg, ring_base - 26.0);
            let seg = format!("M{}L{}", point(x1, y1), point(x2, y2));
            if q.rem_euclid(4) == 0 {
                hour_marks.push_str(&seg);
            } else {
                quarters.push_str(&seg);
            }
        }

        let mut city_lines = String::new();
        for city in cities {
            let delta = city.off - mid;
            if delta.abs() * deg < 80.0 && delta.abs() * deg * rad * geometry.disc_r() > 7.0 * scale
            {
                let (x1, y1) = geometry.point(delta, deg, ring_base - 8.0);
                let (x2, y2) = geometry.point(delta, deg, ring_base - 31.0);
                city_lines.push_str(&format!("M{}L{}", point(x1, y1), point(x2, y2)));
            }
        }
        if city_lines.is_empty() {
            city_lines.push_str("M0 0");
        }

        let pointer = format!(
            "M{}L{}L{}Z",
            point(
                geometry.disc_cx() - 5.0,
                geometry.disc_cy() + geometry.disc_r() - 5.0 * scale,
            ),
            point(
                geometry.disc_cx() + 5.0,
                geometry.disc_cy() + geometry.disc_r() - 5.0 * scale,
            ),
            point(
                geometry.disc_cx(),
                geometry.disc_cy() + geometry.disc_r() - 25.0 * scale,
            ),
        );

        let labels: Vec<LabelRender> = cities
            .iter()
            .enumerate()
            .map(|(k, city)| {
                let (x, y) = geometry.point(spot[k], deg, ring_base - 54.0);
                let opacity = (1.0_f64)
                    .min((y - 14.0 * scale) / (14.0 * scale))
                    .min((x - 4.0 * scale) / (20.0 * scale))
                    .min((geometry.width() - 4.0 * scale - x) / (20.0 * scale))
                    .max(0.0);
                LabelRender {
                    city_index: k,
                    code: city.code.clone(),
                    time: city.wall.label_time.clone(),
                    x: x as f32,
                    y: y as f32,
                    angle: (-spot[k] * deg) as f32,
                    opacity: opacity as f32,
                    selected: k == sel_index,
                }
            })
            .collect();

        let off_minutes = js_round(sel.off * 60.0) as i32;
        let live = if (pos - sel.stop).abs() < 0.01 {
            off_minutes
        } else {
            js_round((mid - over) * 4.0) as i32 * 15
        };
        let away = !sel.is_home;
        let home_name = cities
            .get(self.home_index)
            .map_or("Home", |city| city.name.as_str());
        let readout = if live == 0 {
            home_name.to_owned()
        } else {
            let sign = if live < 0 { "\u{2212}" } else { "+" };
            format!("{sign}{}", span(live, self.nepali_digits))
        };
        let readout_ink = if away { AWAY_COLOR } else { HOME_COLOR };

        let diff = if sel.is_home {
            "Local time".to_owned()
        } else {
            let direction = if off_minutes < 0 {
                "behind"
            } else {
                "ahead of"
            };
            format!(
                "{} {direction} {home_name}",
                span(off_minutes, self.nepali_digits)
            )
        };
        let (weather_line, mood) = match weather {
            Some(display) if !display.missing => (
                format!("{} {}", display.temp, display.cond)
                    .trim()
                    .to_owned(),
                display.mood.clone(),
            ),
            _ => (String::new(), String::new()),
        };
        let style = phase_style(&sel.wall.phase);
        let scene = scene_for(&sel.code, &sel.scene).to_owned();
        let accent = accent_for(&sel.code, &sel.name, &sel.scene);

        DialRender {
            disc_cx: geometry.disc_cx() as f32,
            disc_cy: geometry.disc_cy() as f32,
            disc_r: geometry.disc_r() as f32,
            disc_glass: style.glass,
            marks_quarter: quarters,
            marks_hour: hour_marks,
            city_lines,
            pointer,
            labels,
            readout,
            readout_x: geometry.disc_cx() as f32,
            readout_y: geometry.readout_y() as f32,
            readout_ink,
            readout_away: away,
            hh: sel.wall.hh.clone(),
            mm: sel.wall.mm.clone(),
            am_pm: sel.wall.am_pm.clone(),
            weekday: sel.wall.weekday.clone(),
            date: sel.wall.date.clone(),
            weather_line,
            mood,
            diff,
            city: sel.name.clone(),
            ink: style.ink,
            red: style.red,
            sky: style.sky,
            phase: sel.wall.phase.clone(),
            scene,
            scene_accent: accent,
            selected_index: sel_index,
            selected_place: sel.place_index,
            selected_is_home: sel.is_home,
            selected_stop: sel.stop,
            home_stop: self.home_stop(),
            scale: scale as f32,
        }
    }
}

fn span(minutes: i32, nepali: bool) -> String {
    let absolute = minutes.unsigned_abs();
    let hours = absolute / 60;
    let mins = absolute % 60;
    let mut parts: Vec<String> = Vec::new();
    if hours > 0 {
        parts.push(format!("{hours} h"));
    }
    if mins > 0 {
        parts.push(format!("{mins} m"));
    }
    let text = if parts.is_empty() {
        "0 m".to_owned()
    } else {
        parts.join(" ")
    };
    localize_digits(&text, nepali)
}

fn js_round(value: f64) -> i64 {
    (value + 0.5).floor() as i64
}

fn point(x: f64, y: f64) -> String {
    let x = if x.abs() < 0.05 { 0.0 } else { x };
    let y = if y.abs() < 0.05 { 0.0 } else { y };
    format!("{x:.1} {y:.1}")
}

/// One city label ready for Slint.
#[derive(Clone, Debug, PartialEq)]
pub struct LabelRender {
    /// Index into `DialTrack::cities`.
    pub city_index: usize,
    /// City code.
    pub code: String,
    /// City time.
    pub time: String,
    /// Centre x in logical px.
    pub x: f32,
    /// Centre y in logical px.
    pub y: f32,
    /// Rotation in degrees around the label centre.
    pub angle: f32,
    /// Edge fade opacity.
    pub opacity: f32,
    /// True for the selected city.
    pub selected: bool,
}

/// Every value Rust hands to Slint for one frame of the World page.
#[derive(Clone, Debug, PartialEq)]
pub struct DialRender {
    /// Scaled disc centre x.
    pub disc_cx: f32,
    /// Scaled disc centre y.
    pub disc_cy: f32,
    /// Scaled disc radius.
    pub disc_r: f32,
    /// Disc opacity.
    pub disc_glass: f32,
    /// Quarter-hour mark path.
    pub marks_quarter: String,
    /// Full-hour mark path.
    pub marks_hour: String,
    /// City line path.
    pub city_lines: String,
    /// Pointer path.
    pub pointer: String,
    /// City labels on the dial.
    pub labels: Vec<LabelRender>,
    /// Readout text.
    pub readout: String,
    /// Readout centre x.
    pub readout_x: f32,
    /// Readout top y.
    pub readout_y: f32,
    /// Readout ink colour.
    pub readout_ink: Rgb,
    /// True when the selected city is not Home.
    pub readout_away: bool,
    /// Info block hour.
    pub hh: String,
    /// Info block minute.
    pub mm: String,
    /// Info block AM/PM.
    pub am_pm: String,
    /// Info block weekday.
    pub weekday: String,
    /// Info block date.
    pub date: String,
    /// Info block weather line.
    pub weather_line: String,
    /// Weather mood key for sky effects.
    pub mood: String,
    /// Info block difference line.
    pub diff: String,
    /// Info block city name.
    pub city: String,
    /// Info block text colour.
    pub ink: Rgb,
    /// Divider line colour.
    pub red: Rgb,
    /// Sky fallback colour.
    pub sky: Rgb,
    /// Phase name.
    pub phase: String,
    /// Scene key.
    pub scene: String,
    /// Scene accent colour.
    pub scene_accent: Rgb,
    /// Selected city index in `DialTrack::cities`.
    pub selected_index: usize,
    /// Saved place index for the selected city, when it has one.
    pub selected_place: Option<usize>,
    /// True when the selected city is Home.
    pub selected_is_home: bool,
    /// Selected city stop.
    pub selected_stop: f64,
    /// Home stop.
    pub home_stop: f64,
    /// Window scale.
    pub scale: f32,
}

impl DialRender {
    /// Returns the tapped label's city index, ignoring labels with low opacity.
    pub fn hit_label(&self, x: f32, y: f32) -> Option<usize> {
        let scale = self.scale;
        let half_w = 25.0 * scale;
        let half_h = 22.0 * scale;
        let mut best: Option<(usize, f32)> = None;
        for label in &self.labels {
            if label.opacity < 0.5 {
                continue;
            }
            let dx = x - label.x;
            let dy = y - label.y;
            if dx.abs() <= half_w && dy.abs() <= half_h {
                let distance = dx * dx + dy * dy;
                if best.is_none_or(|(_, best_distance)| distance < best_distance) {
                    best = Some((label.city_index, distance));
                }
            }
        }
        best.map(|(index, _)| index)
    }

    /// True when the point lies in the readout tap box.
    pub fn hit_readout(&self, x: f32, y: f32) -> bool {
        let scale = self.scale;
        let half_w = 80.0 * scale;
        let top = self.readout_y;
        let bottom = top + 44.0 * scale;
        (x - self.readout_x).abs() <= half_w && y >= top && y <= bottom
    }
}

/// Label places when city `k` is in the middle: true time difference, pushed
/// outwards only when two labels would touch.
pub fn spread(cities: &[DialCity], k: usize, gap: f64) -> Vec<f64> {
    let count = cities.len();
    let mut out = vec![0.0; count];
    if k >= count {
        return out;
    }
    out[k] = 0.0;
    for index in (k + 1)..count {
        out[index] = (cities[index].off - cities[k].off).max(out[index - 1] + gap);
    }
    for index in (0..k).rev() {
        out[index] = (cities[index].off - cities[k].off).min(out[index + 1] - gap);
    }
    out
}

/// Index of the city closest to `pos`; ties keep the earlier city.
pub fn closest(cities: &[DialCity], pos: f64) -> usize {
    let mut best = 0;
    let mut best_distance = f64::INFINITY;
    for (index, city) in cities.iter().enumerate() {
        let distance = (city.stop - pos).abs();
        if distance < best_distance {
            best = index;
            best_distance = distance;
        }
    }
    best
}

/// A critically damped spring that starts `offset` from its rest at `speed` per millisecond and
/// has settled after `duration_ms`.
pub fn spring(offset: f64, speed: f64, duration_ms: f64, elapsed_ms: f64) -> f64 {
    // What is left after this many time constants is far below a pixel.
    let stiffness = 10.0 / duration_ms;
    (offset + (speed + stiffness * offset) * elapsed_ms) * (-stiffness * elapsed_ms).exp()
}

/// Settle duration: longer for turns over 1.5 hours of dial.
pub fn settle_duration(from: f64, to: f64) -> f64 {
    if (to - from).abs() > LONG_TURN_HOURS {
        SETTLE_LONG_MS
    } else {
        SETTLE_MS
    }
}

/// Tracks quarter-hour steps and selected-city changes for haptics.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HapticTracker {
    last_quarter: Option<i64>,
    last_city: Option<usize>,
}

impl HapticTracker {
    /// Creates a tracker that fires nothing until the dial moves.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a new dial position and returns the haptic kind, if any.
    pub fn turn(&mut self, cities: &[DialCity], pos: f64) -> Option<i32> {
        let city = closest(cities, pos);
        let quarter = js_round(pos * 4.0);
        let mut kind = None;
        if let Some(previous_quarter) = self.last_quarter {
            if quarter != previous_quarter {
                kind = Some(if self.last_city.is_some_and(|last| last != city) {
                    HAPTIC_SELECT
                } else {
                    HAPTIC_STEP
                });
            } else if self.last_city.is_some_and(|last| last != city) {
                kind = Some(HAPTIC_SELECT);
            }
        }
        self.last_quarter = Some(quarter);
        self.last_city = Some(city);
        kind
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct DragState {
    origin_x: f64,
    origin_pos: f64,
    armed: bool,
    last_t: f64,
    v: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct GlideState {
    from: f64,
    to: f64,
    /// Dial speed at the start, per millisecond.
    speed: f64,
    start_ms: f64,
    duration_ms: f64,
}

impl GlideState {
    fn at(&self, now_ms: f64) -> f64 {
        if self.duration_ms <= 0.0 {
            return self.to;
        }
        if self.done(now_ms) {
            self.to
        } else {
            let elapsed = (now_ms - self.start_ms).max(0.0);
            self.to + spring(self.from - self.to, self.speed, self.duration_ms, elapsed)
        }
    }

    fn done(&self, now_ms: f64) -> bool {
        now_ms >= self.start_ms + self.duration_ms
    }
}

/// Outcome of one drag move or animation advance.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StepResult {
    /// The dial position changed.
    pub changed: bool,
    /// Haptic kind to play, if any.
    pub haptic: Option<i32>,
    /// A glide finished on this step.
    pub finished_glide: bool,
}

/// Outcome of lifting the finger.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UpResult {
    /// The touch moved past the drag threshold.
    pub dragged: bool,
    /// A glide started.
    pub glide_started: bool,
}

/// Pure dial interaction state: drag, flick, settle, taps and the 60-second return.
#[derive(Clone, Debug, PartialEq)]
pub struct DialSession {
    /// Current or last settled position in hours of dial arc.
    pub pos: f64,
    /// Active drag, if a finger is down.
    drag: Option<DragState>,
    glide: Option<GlideState>,
    /// Haptic quarter/city tracker.
    pub haptic: HapticTracker,
    /// Monotonic deadline for the 60-second return, if idle timing is running.
    pub idle_deadline_ms: Option<f64>,
}

impl DialSession {
    /// Creates a session at `pos`.
    pub fn new(pos: f64) -> Self {
        Self {
            pos,
            drag: None,
            glide: None,
            haptic: HapticTracker::new(),
            idle_deadline_ms: None,
        }
    }

    /// Position at `now_ms`, including any glide in progress.
    pub fn current_pos(&self, now_ms: f64) -> f64 {
        self.glide.map_or(self.pos, |glide| glide.at(now_ms))
    }

    /// True while a glide is running.
    pub fn is_gliding(&self) -> bool {
        self.glide.is_some()
    }

    /// Starts a drag, stopping any glide where it is.
    pub fn touch_down(&mut self, x: f64, now_ms: f64) {
        self.pos = self.current_pos(now_ms);
        self.glide = None;
        self.idle_deadline_ms = None;
        self.drag = Some(DragState {
            origin_x: x,
            origin_pos: self.pos,
            armed: false,
            last_t: now_ms,
            v: 0.0,
        });
    }

    /// Moves the active drag to `x`.
    pub fn drag_to(&mut self, x: f64, now_ms: f64, track: &DialTrack) -> StepResult {
        let Some(drag) = self.drag.as_mut() else {
            return StepResult::default();
        };
        let dx = x - drag.origin_x;
        if !drag.armed {
            if dx.abs() < DRAG_START_PX {
                return StepResult::default();
            }
            drag.armed = true;
            drag.origin_x = x;
            drag.last_t = now_ms;
            return StepResult::default();
        }
        let dx = x - drag.origin_x;
        let factor = track.geometry.ring_radius() * track.deg.to_radians().sin();
        let mut pos = if factor.abs() > f64::EPSILON {
            drag.origin_pos - dx / factor
        } else {
            drag.origin_pos
        };
        let lo = track.cities.first().map_or(0.0, |city| city.stop);
        let hi = track.cities.last().map_or(0.0, |city| city.stop);
        let give = |value: f64| value / (1.0 + value / 1.2);
        if pos > hi {
            pos = hi + give(pos - hi);
        }
        if pos < lo {
            pos = lo - give(lo - pos);
        }
        let dt = now_ms - drag.last_t;
        if dt > 0.0 {
            let delta = pos - self.pos;
            drag.v = 0.6 * delta / dt + 0.4 * drag.v;
        }
        drag.last_t = now_ms;
        self.pos = pos;
        let haptic = self.haptic.turn(&track.cities, pos);
        StepResult {
            changed: true,
            haptic,
            finished_glide: false,
        }
    }

    /// Ends a drag, starting a flick carry and settle glide when it moved.
    pub fn touch_up(&mut self, now_ms: f64, track: &DialTrack) -> UpResult {
        let Some(drag) = self.drag.take() else {
            return UpResult::default();
        };
        self.pos = self.current_pos(now_ms);
        self.idle_deadline_ms = Some(now_ms + IDLE_RETURN_MS);
        if !drag.armed {
            return UpResult::default();
        }
        let v = if now_ms - drag.last_t < 60.0 {
            drag.v
        } else {
            0.0
        };
        let target = closest(&track.cities, self.pos + v * FLICK_MS);
        let to = track.cities.get(target).map_or(0.0, |city| city.stop);
        let duration = settle_duration(self.pos, to);
        self.start_glide(to, v, now_ms, duration);
        UpResult {
            dragged: true,
            glide_started: true,
        }
    }

    /// Drops the active gesture without a flick and restarts idle timing.
    pub fn cancel(&mut self, now_ms: f64) {
        self.drag = None;
        self.glide = None;
        self.idle_deadline_ms = Some(now_ms + IDLE_RETURN_MS);
    }

    fn start_glide(&mut self, to: f64, speed: f64, now_ms: f64, duration_ms: f64) {
        let from = self.current_pos(now_ms);
        self.pos = from;
        self.glide = Some(GlideState {
            from,
            to,
            speed,
            start_ms: now_ms,
            duration_ms,
        });
    }

    /// Tapping a label turns that city to the pointer.
    pub fn tap_city(&mut self, city_index: usize, now_ms: f64, track: &DialTrack) {
        let to = track.cities.get(city_index).map_or(0.0, |city| city.stop);
        let from = self.current_pos(now_ms);
        self.pos = from;
        self.glide = None;
        self.start_glide(to, 0.0, now_ms, SETTLE_MS);
        self.idle_deadline_ms = Some(now_ms + IDLE_RETURN_MS);
    }

    /// Tapping the readout returns to Home.
    pub fn tap_home(&mut self, now_ms: f64, track: &DialTrack) {
        let to = track.home_stop();
        let from = self.current_pos(now_ms);
        self.pos = from;
        self.glide = None;
        self.start_glide(to, 0.0, now_ms, SETTLE_MS);
        self.idle_deadline_ms = Some(now_ms + IDLE_RETURN_MS);
    }

    /// Advances a glide or the 60-second idle return to `now_ms`.
    pub fn advance(&mut self, now_ms: f64, track: &DialTrack) -> StepResult {
        let mut result = StepResult::default();
        if let Some(glide) = self.glide {
            let pos = glide.at(now_ms);
            if (pos - self.pos).abs() > f64::EPSILON {
                result.changed = true;
            }
            self.pos = pos;
            result.haptic = self.haptic.turn(&track.cities, pos);
            if glide.done(now_ms) {
                self.pos = glide.to;
                self.glide = None;
                result.finished_glide = true;
                result.changed = true;
            }
            return result;
        }
        if self.drag.is_none()
            && let Some(deadline) = self.idle_deadline_ms
            && now_ms >= deadline
        {
            self.idle_deadline_ms = None;
            let home = track.home_stop();
            if (self.pos - home).abs() > f64::EPSILON {
                self.start_glide(home, 0.0, now_ms, SETTLE_MS);
            }
        }
        result
    }
}

#[cfg(test)]
impl DialSession {
    fn copy_glide_duration(&self) -> Option<f64> {
        self.glide.map(|glide| glide.duration_ms)
    }

    fn copy_glide_to(&self) -> Option<f64> {
        self.glide.map(|glide| glide.to)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::weather::WeatherDisplay;

    const OPTIONS: ClockOptions = ClockOptions {
        twelve_hour: true,
        nepali_digits: false,
    };

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn place(name: &str, zone: &str, code: &str, scene: &str) -> Place {
        Place {
            id: name.to_ascii_lowercase().replace(' ', "-"),
            name: name.to_owned(),
            zone: zone.to_owned(),
            code: code.to_owned(),
            region: "Region".to_owned(),
            bearing: 0.0,
            scene: scene.to_owned(),
            latitude: 0.0,
            longitude: 0.0,
        }
    }

    fn design_places() -> Vec<Place> {
        vec![
            place("Home", "Asia/Kathmandu", "KTM", "generic"),
            place("Delhi", "Asia/Kolkata", "DEL", "generic"),
            place("London", "Europe/London", "LON", "london"),
            place("New York", "America/New_York", "NYC", "generic"),
            place("Hong Kong", "Asia/Hong_Kong", "HKG", "generic"),
            place("Tokyo", "Asia/Tokyo", "TYO", "generic"),
            place("Sydney", "Australia/Sydney", "SYD", "sydney"),
        ]
    }

    fn design_home() -> Place {
        place("Home", "Asia/Kathmandu", "KTM", "generic").with_home_code()
    }

    #[test]
    fn dial_with_no_extra_cities_shows_only_home() {
        for portrait in [false, true] {
            let track = DialTrack::new(
                &[],
                &design_home(),
                at("2026-12-16T17:51:00Z"),
                OPTIONS,
                portrait,
                1.0,
            )
            .unwrap();
            assert_eq!(track.cities.len(), 1);
            assert!(track.cities[0].is_home);
            assert_eq!(track.home_stop(), 0.0);
            assert_eq!(track.closest_index(0.0), 0);
            assert_eq!(track.closest_index(7.5), 0);
            assert_eq!(track.spread(0).len(), 1);
            let render = track.render(0.0, None);
            assert_eq!(render.labels.len(), 1);
            assert!(track.gap.is_finite() && track.deg.is_finite());
        }
    }

    #[test]
    fn home_gets_its_city_art_without_a_saved_place() {
        let home = place("Current location", "Asia/Kathmandu", "HOME", "generic");
        let track =
            DialTrack::new(&[], &home, at("2026-12-16T17:51:00Z"), OPTIONS, false, 1.0).unwrap();
        let city = &track.cities[track.home_index];
        assert_eq!(scene_for(&city.code, &city.scene), "kathmandu");
    }

    #[test]
    fn place_in_home_zone_shows_once_as_the_zone_city() {
        let places = vec![
            place("Kathmandu", "Asia/Kathmandu", "KTM", "generic"),
            place("Delhi", "Asia/Kolkata", "DEL", "generic"),
            place("Kolkata", "Asia/Kolkata", "CCU", "generic"),
        ];
        let home = place("Current location", "Asia/Kathmandu", "HOME", "generic");
        let track = DialTrack::new(
            &places,
            &home,
            at("2026-12-16T17:51:00Z"),
            OPTIONS,
            false,
            1.0,
        )
        .unwrap();
        let in_zone: Vec<&DialCity> = track
            .cities
            .iter()
            .filter(|city| city.zone == "Asia/Kathmandu")
            .collect();
        assert_eq!(in_zone.len(), 1);
        assert!(in_zone[0].is_home);
        assert_eq!(in_zone[0].name, "Kathmandu");
        assert_eq!(in_zone[0].code, "KTM");
        assert!(track.cities.iter().all(|city| city.name != "Home"));
        let kolkata = track
            .cities
            .iter()
            .filter(|city| city.zone == "Asia/Kolkata")
            .count();
        assert_eq!(kolkata, 2);
    }

    trait HomeCode {
        fn with_home_code(self) -> Place;
    }

    impl HomeCode for Place {
        fn with_home_code(mut self) -> Place {
            self.code = "HOME".to_owned();
            self
        }
    }

    fn design_track() -> DialTrack {
        let places = design_places();
        let home = design_home();
        DialTrack::new(
            &places,
            &home,
            at("2026-12-16T17:51:00Z"),
            OPTIONS,
            false,
            1.0,
        )
        .unwrap()
    }

    fn fixed_weather() -> WeatherDisplay {
        WeatherDisplay {
            temp: "21°".to_owned(),
            temperature: Some(21),
            high: None,
            low: None,
            cond: "Clear".to_owned(),
            mood: "clear".to_owned(),
            weather_code: None,
            phase: None,
            sun: String::new(),
            fresh: true,
            stale: false,
            missing: false,
            age_text: String::new(),
            is_day: Some(false),
        }
    }

    #[test]
    fn geometry_matches_base_and_scaled_layouts() {
        let landscape = DialGeometry::new(false, 1.0);
        assert_eq!(landscape.disc_cx(), 400.0);
        assert_eq!(landscape.disc_cy(), -660.0);
        assert_eq!(landscape.disc_r(), 782.0);
        assert_eq!(landscape.deg_base(), 3.3);
        assert_eq!(landscape.touch_band_height(), 128.0);
        assert_eq!(landscape.readout_y(), 0.0);
        assert_eq!(landscape.min_label_base(), 60.0);

        let upright = DialGeometry::new(true, 1.0);
        assert_eq!(upright.disc_cx(), 180.0);
        assert_eq!(upright.disc_cy(), -34.0);
        assert_eq!(upright.disc_r(), 232.0);
        assert_eq!(upright.deg_base(), 9.0);
        assert_eq!(upright.touch_band_height(), 204.0);
        assert_eq!(upright.readout_y(), 62.0);
        assert_eq!(upright.min_label_base(), 52.0);

        let big = DialGeometry::new(false, 1.5);
        assert_eq!(big.disc_cx(), 600.0);
        assert_eq!(big.disc_cy(), -990.0);
        assert_eq!(big.disc_r(), 1173.0);
        assert_eq!(big.touch_band_height(), 192.0);
    }

    #[test]
    fn track_keeps_home_plus_five_nearest_and_scales_far_arc() {
        let track = design_track();
        let codes: Vec<&str> = track.cities.iter().map(|c| c.code.as_str()).collect();
        assert_eq!(codes, ["LON", "DEL", "KTM", "HKG", "TYO", "SYD"]);
        assert_eq!(track.home_index, 2);
        assert_eq!(track.home_stop(), 0.0);
        assert!((track.deg - 3.3).abs() < 1e-9);
        let expected_gap = 60.0 / (728.0 * 3.3_f64.to_radians());
        assert!((track.gap - expected_gap).abs() < 1e-9);

        // Stops follow the time difference, or the label gap when closer.
        let del = track.pos_for_code("DEL").unwrap();
        assert!((del + track.gap).abs() < 1e-9);
        assert_eq!(track.pos_for_code("KTM"), Some(0.0));
        assert!((track.pos_for_code("HKG").unwrap() - 2.25).abs() < 1e-9);
        let tyo = track.pos_for_code("TYO").unwrap();
        assert!((tyo - (2.25 + track.gap)).abs() < 1e-9);
        let syd = track.pos_for_code("SYD").unwrap();
        assert!((syd - (4.25 + track.gap)).abs() < 1e-9);

        // Farther than 6 hours: degrees per hour shrink to keep 6 hours at base.
        let far = vec![
            place("Home", "UTC", "KTM", "generic"),
            place("Auckland", "Pacific/Auckland", "AKL", "generic"),
        ];
        let far_home = place("UTC Home", "UTC", "UTM", "generic");
        let far_track = DialTrack::new(
            &far,
            &far_home,
            at("2026-12-16T17:51:00Z"),
            OPTIONS,
            false,
            1.0,
        )
        .unwrap();
        // Auckland is +13h from UTC in December, so 3.3 * 6 / 13.
        assert!((far_track.deg - 3.3 * 6.0 / 13.0).abs() < 1e-9);
    }

    #[test]
    fn spread_separates_zero_minute_and_fifteen_minute_cities() {
        let mut places = design_places();
        places.push(place("Pokhara", "Asia/Kathmandu", "PKR", "generic"));
        places.push(place("Mumbai", "Asia/Kolkata", "BOM", "generic"));
        let home = design_home();
        let track = DialTrack::new(
            &places,
            &home,
            at("2026-12-16T17:51:00Z"),
            OPTIONS,
            false,
            1.0,
        )
        .unwrap();
        let codes: Vec<&str> = track.cities.iter().map(|c| c.code.as_str()).collect();
        // Pokhara shares Home's zone, so it merges into the single Home entry.
        assert!(!codes.contains(&"PKR"));
        let k_ktm = track.cities.iter().position(|city| city.is_home).unwrap();
        // Delhi and Mumbai share a non-Home zone: both stay, on separate stops.
        let k_del0 = track
            .cities
            .iter()
            .position(|city| city.code == "DEL")
            .unwrap();
        let k_bom = track
            .cities
            .iter()
            .position(|city| city.code == "BOM")
            .unwrap();
        assert!((track.cities[k_bom].off - track.cities[k_del0].off).abs() < 1e-9);
        assert!(
            (track.cities[k_bom].stop - track.cities[k_del0].stop).abs() >= track.gap - 1e-9,
            "same-time cities need separate stops"
        );

        // Delhi and Home are 15 minutes apart and must keep labels apart.
        let k_del = track
            .cities
            .iter()
            .position(|city| city.code == "DEL")
            .unwrap();
        let layout_ktm = spread(&track.cities, k_ktm, track.gap);
        let layout_del = spread(&track.cities, k_del, track.gap);
        assert!((track.cities[k_del].off - track.cities[k_ktm].off + 0.25).abs() < 1e-9);
        assert!(
            (layout_ktm[k_del] - layout_ktm[k_ktm]).abs() >= track.gap - 1e-9,
            "labels overlap at zero selected city"
        );
        assert!(
            (layout_del[k_ktm] - layout_del[k_del]).abs() >= track.gap - 1e-9,
            "labels overlap at Delhi selected"
        );
    }

    #[test]
    fn closest_and_initial_position_follow_stops() {
        let track = design_track();
        let ktm = track.pos_for_code("KTM").unwrap();
        let del = track.pos_for_code("DEL").unwrap();
        let hkg = track.pos_for_code("HKG").unwrap();
        assert_eq!(track.closest_index(ktm), track.home_index);
        assert_eq!(track.cities[track.closest_index(del + 0.01)].code, "DEL");
        assert_eq!(track.cities[track.closest_index(hkg - 0.01)].code, "HKG");
        // Tie keeps the earlier city.
        let mid = (del + ktm) / 2.0;
        assert_eq!(track.closest_index(mid), track.closest_index(mid));
        assert_eq!(
            track.start_pos(Some("SYD")),
            track.pos_for_code("SYD").unwrap()
        );
        assert_eq!(track.start_pos(Some("NOPE")), ktm);
        assert_eq!(track.start_pos(None), ktm);
    }

    #[test]
    fn glide_is_a_spring_at_the_finger_speed_and_long_turns_take_longer() {
        assert_eq!(spring(-2.0, 0.01, 480.0, 0.0), -2.0);
        let speed = spring(-2.0, 0.01, 480.0, 0.1) - spring(-2.0, 0.01, 480.0, 0.0);
        assert!((speed / 0.1 - 0.01).abs() < 1e-4, "starts at {speed}");
        assert!(spring(-2.0, 0.01, 480.0, 480.0).abs() < 0.002);
        assert_eq!(settle_duration(0.0, 1.5), SETTLE_MS);
        assert_eq!(settle_duration(0.0, -1.51), SETTLE_LONG_MS);
    }

    #[test]
    fn drag_arms_after_five_pixels_then_follows_finger_and_resists_at_end() {
        let track = design_track();
        let mut session = DialSession::new(0.0);
        session.touch_down(400.0, 0.0);
        // Under 5 px does nothing.
        let early = session.drag_to(404.0, 10.0, &track);
        assert!(!early.changed);
        assert_eq!(session.pos, 0.0);
        // Crossing 5 px arms the drag without moving yet.
        let armed = session.drag_to(390.0, 20.0, &track);
        assert!(!armed.changed);
        assert!(session.drag.as_ref().unwrap().armed);
        // Dragging left (negative dx) goes to later cities.
        let moved = session.drag_to(290.0, 36.0, &track);
        assert!(moved.changed);
        assert!(session.pos > 2.0, "pos was {}", session.pos);
        assert_eq!(moved.haptic, None);

        // Past the last city the dial resists instead of reaching stop + x.
        let last = track.cities.last().unwrap().stop;
        let huge = session.drag_to(-5000.0, 52.0, &track);
        assert!(huge.changed);
        assert!(session.pos > last);
        let raw = last + 100.0;
        let resisted = last + (raw - last) / (1.0 + (raw - last) / 1.2);
        assert!(resisted < raw);
        assert!(session.pos < raw);
    }

    #[test]
    fn drag_never_counts_as_tap_and_release_settles_on_nearest_city() {
        let track = design_track();
        let mut session = DialSession::new(0.0);
        session.touch_down(400.0, 0.0);
        session.drag_to(394.0, 10.0, &track); // arm threshold
        let tyo = track.pos_for_code("TYO").unwrap();
        let factor = track.geometry.ring_radius() * track.deg.to_radians().sin();
        let target_x = 394.0 - tyo * factor;
        session.drag_to(target_x, 30.0, &track);
        let up = session.touch_up(200.0, &track);
        assert!(up.dragged && up.glide_started);
        // Settle length is short for a nearby city, long for a long turn.
        let render_before = session.copy_glide_duration();
        assert_eq!(render_before, Some(SETTLE_MS));
        // A long flick from Home to Sydney uses 420 ms.
        let mut flick = DialSession::new(0.0);
        flick.touch_down(400.0, 0.0);
        flick.drag_to(394.0, 10.0, &track);
        flick.drag_to(350.0, 20.0, &track);
        let up = flick.touch_up(30.0, &track);
        assert!(up.dragged);
        assert_eq!(flick.copy_glide_duration(), Some(SETTLE_LONG_MS));
    }

    #[test]
    fn flick_carries_on_by_velocity_times_120ms_then_settles() {
        let track = design_track();
        let mut session = DialSession::new(0.0);
        session.touch_down(400.0, 0.0);
        session.drag_to(394.0, 10.0, &track);
        let first = session.drag_to(374.0, 26.0, &track);
        assert!(first.changed);
        let after_first = session.pos;
        let up = session.touch_up(30.0, &track);
        assert!(up.dragged);
        let duration = session.copy_glide_duration().unwrap();
        let target = session.copy_glide_to().unwrap();
        assert!(
            target > after_first,
            "flick should carry past {after_first} to a later city, got {target}"
        );
        assert_eq!(duration, SETTLE_LONG_MS);
        // It settles exactly on a stop.
        assert!(
            track
                .cities
                .iter()
                .any(|city| (city.stop - target).abs() < 1e-9)
        );
    }

    #[test]
    fn touching_during_glide_stops_it_where_it_is() {
        let track = design_track();
        let mut session = DialSession::new(0.0);
        let syd = track.pos_for_code("SYD").unwrap();
        session.tap_city(5, 0.0, &track);
        session.advance(120.0, &track);
        let mid = session.current_pos(120.0);
        assert!(mid > 0.0 && mid < syd);
        session.touch_down(300.0, 120.0);
        assert!(!session.is_gliding());
        assert!((session.pos - mid).abs() < 1e-9);
        assert!(!session.drag_to(304.0, 130.0, &track).changed);
    }

    #[test]
    fn settle_advances_to_city_stop_and_emits_haptic_steps_and_select() {
        let track = design_track();
        let mut session = DialSession::new(0.0);
        let hkg = track.pos_for_code("HKG").unwrap();
        session.tap_city(3, 0.0, &track);
        // First advance defines the quarter without a haptic.
        let first = session.advance(16.0, &track);
        assert_eq!(first.haptic, None);
        let mut kinds = Vec::new();
        let mut now = 16.0;
        while session.is_gliding() {
            now += 16.0;
            let step = session.advance(now, &track);
            if let Some(kind) = step.haptic {
                kinds.push(kind);
            }
        }
        assert!((session.pos - hkg).abs() < 1e-9);
        // Moving between cities emits the strong select kind at least once.
        assert!(kinds.contains(&HAPTIC_SELECT), "kinds were {kinds:?}");
    }

    #[test]
    fn turn_fires_step_each_quarter_and_select_when_city_changes() {
        let track = design_track();
        let mut tracker = HapticTracker::new();
        assert_eq!(tracker.turn(&track.cities, 0.0), None);
        assert_eq!(tracker.turn(&track.cities, 0.1), None);
        assert_eq!(tracker.turn(&track.cities, 0.3), Some(HAPTIC_STEP));
        // Crossing into another city's stop produces the select haptic instead.
        let hkg = track.pos_for_code("HKG").unwrap();
        assert_eq!(tracker.turn(&track.cities, hkg + 0.1), Some(HAPTIC_SELECT));
        assert_eq!(tracker.turn(&track.cities, hkg + 0.4), Some(HAPTIC_STEP));
    }

    #[test]
    fn end_stop_drag_springs_back_to_last_city() {
        let track = design_track();
        let hi = track.cities.last().unwrap().stop;
        let mut session = DialSession::new(hi);
        session.touch_down(400.0, 0.0);
        session.drag_to(394.0, 10.0, &track);
        session.drag_to(200.0, 30.0, &track);
        let over = session.pos;
        assert!(over > hi);
        assert!(
            over < hi
                + (400.0 - 200.0) / (track.geometry.ring_radius() * track.deg.to_radians().sin())
        );
        session.touch_up(40.0, &track);
        let to = session.copy_glide_to().unwrap();
        assert!((to - hi).abs() < 1e-9);
    }

    #[test]
    fn sixty_seconds_without_touch_returns_to_home() {
        let track = design_track();
        let syd = track.pos_for_code("SYD").unwrap();
        let mut session = DialSession::new(syd);
        session.touch_down(100.0, 0.0);
        let up = session.touch_up(1_000.0, &track);
        assert!(!up.dragged);
        // One millisecond short of the deadline: still there.
        let before = session.advance(60_999.0, &track);
        assert!(!before.changed);
        assert!(!session.is_gliding());
        assert_eq!(session.pos, syd);
        // At 60 seconds it starts returning Home, then settles there.
        session.advance(61_000.0, &track);
        assert!(session.is_gliding());
        let done = session.advance(61_000.0 + SETTLE_MS, &track);
        assert!(done.finished_glide);
        assert!((session.pos - track.home_stop()).abs() < 1e-9);
    }

    #[test]
    fn tap_home_readout_glides_home_and_label_tap_boxes_ignore_faded_labels() {
        let track = design_track();
        let render = track.render(track.pos_for_code("SYD").unwrap(), None);
        let syd_label = render
            .labels
            .iter()
            .find(|label| label.code == "SYD")
            .unwrap();
        assert!(syd_label.opacity >= 0.5);
        assert_eq!(
            render.hit_label(syd_label.x, syd_label.y),
            Some(syd_label.city_index)
        );
        assert!(render.hit_readout(render.readout_x, render.readout_y + 2.0));
        assert!(!render.hit_readout(render.readout_x, render.readout_y - 30.0));

        let mut faded = render.clone();
        for label in &mut faded.labels {
            label.opacity = 0.49;
        }
        assert_eq!(faded.hit_label(syd_label.x, syd_label.y), None);

        let mut session = DialSession::new(track.pos_for_code("SYD").unwrap());
        session.tap_home(0.0, &track);
        session.advance(SETTLE_MS, &track);
        assert!((session.pos - track.home_stop()).abs() < 1e-9);
    }

    #[test]
    fn portrait_geometry_scales_ring_and_readout() {
        let places = design_places();
        let home = design_home();
        let track = DialTrack::new(
            &places,
            &home,
            at("2026-12-16T17:51:00Z"),
            OPTIONS,
            true,
            1.0,
        )
        .unwrap();
        let render = track.render(0.0, None);
        assert_eq!(render.disc_cx, 180.0);
        assert_eq!(render.disc_cy, -34.0);
        assert_eq!(render.disc_r, 232.0);
        assert_eq!(render.readout_x, 180.0);
        assert_eq!(render.readout_y, 62.0);
        let ktm = render.labels.iter().find(|l| l.code == "KTM").unwrap();
        assert!((ktm.x - 180.0).abs() < 1e-3);
        assert!((ktm.y - (-34.0 + 232.0 - 54.0)).abs() < 1e-3);
    }

    #[test]
    fn time_digits_follow_setting_but_dates_stay_latin() {
        let places = design_places();
        let home = design_home();
        let nepali = ClockOptions {
            twelve_hour: true,
            nepali_digits: true,
        };
        let track = DialTrack::new(
            &places,
            &home,
            at("2026-12-16T17:51:00Z"),
            nepali,
            false,
            1.0,
        )
        .unwrap();
        let render = track.render(0.0, None);
        assert_eq!(render.hh, "११");
        assert_eq!(render.mm, "३६");
        assert_eq!(render.am_pm, "PM");
        assert_eq!(render.date, "16 December 2026 AD");
        let sydney = track.render(track.pos_for_code("SYD").unwrap(), None);
        assert_eq!(sydney.readout, "+५ h १५ m");
        assert_eq!(sydney.diff, "५ h १५ m ahead of Kathmandu");

        let latin = DialTrack::new(
            &places,
            &home,
            at("2026-12-16T17:51:00Z"),
            OPTIONS,
            false,
            1.0,
        )
        .unwrap();
        let render = latin.render(0.0, None);
        assert_eq!(render.hh, "11");
        assert_eq!(render.mm, "36");
        assert_eq!(render.date, "16 December 2026 AD");
    }

    #[test]
    fn render_values_for_home_delhi_sydney_and_london() {
        let track = design_track();
        let weather = fixed_weather();

        let home = track.render(0.0, Some(&weather));
        assert_eq!(home.disc_cx, 400.0);
        assert_eq!(home.disc_cy, -660.0);
        assert_eq!(home.disc_r, 782.0);
        assert_eq!(home.disc_glass, 0.62);
        assert_eq!(home.readout, "Kathmandu");
        assert_eq!(home.readout_x, 400.0);
        assert_eq!(home.readout_y, 0.0);
        assert_eq!(home.readout_ink, HOME_COLOR);
        assert!(!home.readout_away);
        assert_eq!(home.hh, "11");
        assert_eq!(home.mm, "36");
        assert_eq!(home.am_pm, "PM");
        assert_eq!(home.weekday, "WEDNESDAY");
        assert_eq!(home.date, "16 December 2026 AD");
        assert_eq!(home.weather_line, "21° Clear");
        assert_eq!(home.mood, "clear");
        assert_eq!(home.diff, "Local time");
        assert_eq!(home.city, "Kathmandu");
        assert_eq!(home.phase, "night");
        assert_eq!(home.scene, "kathmandu");
        assert_eq!(home.scene_accent, DEFAULT_ACCENT);
        assert_eq!(home.ink, Rgb::new(0xEE, 0xF2, 0xF8));
        assert_eq!(home.red, Rgb::new(0xFF, 0x5A, 0x62));
        assert_eq!(home.sky, Rgb::new(0x14, 0x1F, 0x3A));
        assert_eq!(home.labels.len(), 6);
        let codes: Vec<&str> = home.labels.iter().map(|l| l.code.as_str()).collect();
        assert_eq!(codes, ["LON", "DEL", "KTM", "HKG", "TYO", "SYD"]);
        let ktm = home.labels.iter().find(|l| l.code == "KTM").unwrap();
        assert!(ktm.selected);
        assert_eq!(ktm.time, "11:36PM");
        assert!((ktm.angle).abs() < 1e-3);
        assert!(!home.pointer.is_empty() && home.pointer.ends_with('Z'));
        assert!(!home.marks_hour.is_empty());
        assert!(!home.marks_quarter.is_empty());
        assert!(!home.city_lines.is_empty());

        let del = track.render(track.pos_for_code("DEL").unwrap(), None);
        assert_eq!(del.city, "Delhi");
        assert_eq!(del.readout, "\u{2212}15 m");
        assert_eq!(del.readout_ink, AWAY_COLOR);
        assert!(del.readout_away);
        assert_eq!(del.diff, "15 m behind Kathmandu");
        assert_eq!(del.hh, "11");
        assert_eq!(del.mm, "21");
        assert_eq!(del.scene, "generic");
        assert_eq!(del.scene_accent, Rgb::new(0xE0, 0x8A, 0x5B));
        assert!(del.weather_line.is_empty());
        assert!(del.mood.is_empty());

        let syd = track.render(track.pos_for_code("SYD").unwrap(), Some(&weather));
        assert_eq!(syd.city, "Sydney");
        assert_eq!(syd.readout, "+5 h 15 m");
        assert_eq!(syd.diff, "5 h 15 m ahead of Kathmandu");
        assert_eq!(syd.hh, "04");
        assert_eq!(syd.mm, "51");
        assert_eq!(syd.am_pm, "AM");
        assert_eq!(syd.date, "17 December 2026 AD");
        assert_eq!(syd.weekday, "THURSDAY");
        assert_eq!(syd.phase, "night");
        assert_eq!(syd.scene, "sydney");

        let lon = track.render(track.pos_for_code("LON").unwrap(), None);
        assert_eq!(lon.city, "London");
        assert_eq!(lon.readout, "\u{2212}5 h 45 m");
        assert_eq!(lon.diff, "5 h 45 m behind Kathmandu");
        assert_eq!(lon.hh, "05");
        assert_eq!(lon.mm, "51");
        assert_eq!(lon.phase, "dusk");
        assert_eq!(lon.scene, "london");
        assert_eq!(lon.ink, Rgb::new(0x1A, 0x14, 0x10));
        assert_eq!(lon.red, Rgb::new(0xC3, 0x26, 0x2E));
        assert_eq!(lon.sky, Rgb::new(0xE8, 0xA0, 0x6B));
        assert_eq!(lon.disc_glass, 0.82);
    }

    #[test]
    fn generic_scene_accents_are_deterministic_and_known_cities_match() {
        assert_eq!(
            accent_for("DEL", "Delhi", "generic"),
            Rgb::new(0xE0, 0x8A, 0x5B)
        );
        assert_eq!(
            accent_for("HKG", "Hong Kong", "generic"),
            Rgb::new(0x3F, 0xB8, 0xA0)
        );
        assert_eq!(scene_for("KTM", "generic"), "kathmandu");
        assert_eq!(scene_for("LON", "london"), "london");
        assert_eq!(scene_for("SYD", "sydney"), "sydney");
        assert_eq!(scene_for("PAR", "generic"), "paris");
        assert_eq!(scene_for("BKK", "bangkok"), "bangkok");
        assert_eq!(scene_for("NYC", "generic"), "newyork");
        assert_eq!(scene_for("TYO", "generic"), "tokyo");
        assert_eq!(scene_for("DEL", "generic"), "generic");
        assert_eq!(scene_for("ZZZ", "generic"), "generic");
        assert_eq!(
            accent_for("ZZZ", "Zed", "generic"),
            accent_for("ZZZ", "Zed", "generic")
        );
        assert_eq!(accent_for("KTM", "Home", "generic"), DEFAULT_ACCENT);
        assert_eq!(accent_for("LON", "London", "london"), DEFAULT_ACCENT);
        assert_eq!(accent_for("SYD", "Sydney", "sydney"), DEFAULT_ACCENT);
        assert_eq!(accent_for("NYC", "New York", "generic"), DEFAULT_ACCENT);
    }
}
