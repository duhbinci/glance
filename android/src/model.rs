//! Rust-side views of the core page models, ready for Slint properties.

use glance_core::clock::{ClockModel, localize_digits};
use glance_core::world::WorldModel;
use slint::SharedString;

use crate::sample::{self, CityMeta};
use crate::ui::DialLabel;

/// Split parts of a formatted clock for the two-line PhoneBox clock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClockParts {
    /// Padded two-digit hour.
    pub hh: String,
    /// Two-digit minute.
    pub mm: String,
    /// Lowercase am/pm, empty on a 24-hour clock.
    pub am_pm: String,
}

/// Slint-ready values for the Home page.
#[derive(Clone, Debug, PartialEq)]
pub struct HomeViewModel {
    /// Padded two-digit hour in Nepali digits.
    pub hh: SharedString,
    /// Two-digit minute in Nepali digits.
    pub mm: SharedString,
    /// Uppercase weekday.
    pub weekday: SharedString,
    /// Day of month in Nepali digits.
    pub day: SharedString,
    /// Uppercase month and year in Nepali digits.
    pub month_year: SharedString,
    /// Bikram Sambat day in Devanagari digits.
    pub np_day: SharedString,
    /// Bikram Sambat month and year in Nepali.
    pub np_month_year: SharedString,
    /// Current temperature in Nepali digits.
    pub temp: SharedString,
    /// Weather condition text.
    pub cond: SharedString,
    /// Weather mood key for the line icon.
    pub mood: SharedString,
    /// High/low line in Nepali digits.
    pub detail: SharedString,
}

/// Slint-ready values for the World clock page.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldViewModel {
    /// Padded two-digit hour of the selected city.
    pub hh: SharedString,
    /// Two-digit minute of the selected city.
    pub mm: SharedString,
    /// Uppercase AM/PM of the selected city.
    pub am_pm: SharedString,
    /// Uppercase weekday.
    pub weekday: SharedString,
    /// Day of month.
    pub day: SharedString,
    /// Uppercase month.
    pub month: SharedString,
    /// Selected city name, or `Home`.
    pub city: SharedString,
    /// Current temperature.
    pub temp: SharedString,
    /// Weather condition text.
    pub cond: SharedString,
    /// Weather mood key for the line icon.
    pub mood: SharedString,
    /// Region and time difference line.
    pub region: SharedString,
    /// Sunrise/sunset line.
    pub sun: SharedString,
    /// Home time shown in the hub.
    pub hub_time: SharedString,
    /// Compass city labels and offsets.
    pub labels: Vec<DialLabel>,
    /// Current card rotation in degrees.
    pub rotation: f32,
    /// True when the Home hub is selected.
    pub home_selected: bool,
}

/// Splits a formatted time into the two-line clock parts.
pub fn clock_parts(model: &ClockModel) -> ClockParts {
    let (hour, minute) = model.time.split_once(':').unwrap_or((&model.time, "00"));
    ClockParts {
        hh: hour.to_owned(),
        mm: minute.to_owned(),
        am_pm: model.am_pm.clone(),
    }
}

/// Converts a Home clock model and its sample weather into Slint values.
pub fn home_view(model: &ClockModel, meta: CityMeta) -> HomeViewModel {
    let parts = clock_parts(model);
    let ne = |text: &str| localize_digits(text, true);
    HomeViewModel {
        hh: SharedString::from(parts.hh),
        mm: SharedString::from(parts.mm),
        weekday: SharedString::from(model.weekday.to_uppercase()),
        day: SharedString::from(model.day.as_str()),
        month_year: SharedString::from(format!("{} {}", model.month.to_uppercase(), model.year)),
        np_day: SharedString::from(model.np_day.as_str()),
        np_month_year: SharedString::from(format!("{} {}", model.np_month, model.np_year)),
        temp: SharedString::from(format!("{}°", ne(&meta.temperature.to_string()))),
        cond: SharedString::from(sample::condition(meta.mood)),
        mood: SharedString::from(meta.mood),
        detail: SharedString::from(format!(
            "H {}° · L {}°",
            ne(&meta.high.to_string()),
            ne(&meta.low.to_string())
        )),
    }
}

fn ahead_text(minutes: i32) -> String {
    if minutes == 0 {
        return "same time as Home".to_owned();
    }
    let absolute = minutes.unsigned_abs();
    let hours = absolute / 60;
    let mins = absolute % 60;
    let mut amount = String::new();
    if hours > 0 {
        amount.push_str(&format!("{hours} h"));
    }
    if mins > 0 {
        if !amount.is_empty() {
            amount.push(' ');
        }
        amount.push_str(&format!("{mins} min"));
    }
    let direction = if minutes > 0 { "ahead of" } else { "behind" };
    format!("{amount} {direction} Home")
}

/// Builds the compass city labels with collision separation in normalized dial-radius units.
pub fn dial_labels(world: &WorldModel, rotation: f32, selected: Option<usize>) -> Vec<DialLabel> {
    let count = world.cities.len();
    let mut points: Vec<(f32, f32)> = Vec::with_capacity(count);
    let mut meta: Vec<CityMeta> = Vec::with_capacity(count);
    for index in 0..count {
        let item = sample::city_meta(index).unwrap_or(sample::home_meta());
        meta.push(item);
        let angle = (item.bearing + rotation).to_radians();
        points.push((angle.sin() * 0.56, -angle.cos() * 0.56));
    }

    let box_w = 0.35_f32;
    let box_h = 0.27_f32;
    for _ in 0..14 {
        for a in 0..count {
            for b in (a + 1)..count {
                let dx = points[b].0 - points[a].0;
                let dy = points[b].1 - points[a].1;
                let ox = box_w + 0.05 - dx.abs();
                let oy = box_h + 0.03 - dy.abs();
                if ox <= 0.0 || oy <= 0.0 {
                    continue;
                }
                if oy < ox {
                    let shift = if dy < 0.0 { -1.0 } else { 1.0 } * oy / 2.0;
                    points[a].1 -= shift;
                    points[b].1 += shift;
                } else {
                    let shift = if dx < 0.0 { -1.0 } else { 1.0 } * ox / 2.0;
                    points[a].0 -= shift;
                    points[b].0 += shift;
                }
            }
        }
        for k in 0..4 {
            let angle = (rotation + k as f32 * 90.0).to_radians();
            let cx = angle.sin() * 0.8;
            let cy = -angle.cos() * 0.8;
            for point in &mut points {
                let dx = point.0 - cx;
                let dy = point.1 - cy;
                let ox = 0.233 - dx.abs();
                let oy = 0.193 - dy.abs();
                if ox > 0.0 && oy > 0.0 {
                    if oy < ox {
                        point.1 += if dy < 0.0 { -1.0 } else { 1.0 } * oy;
                    } else {
                        point.0 += if dx < 0.0 { -1.0 } else { 1.0 } * ox;
                    }
                }
            }
        }
    }

    world
        .cities
        .iter()
        .enumerate()
        .map(|(index, city)| {
            let (mut x, mut y) = points.get(index).copied().unwrap_or((0.0, -0.56));
            let length = (x * x + y * y).sqrt();
            let max_radius = if count > 6 { 1.05 } else { 0.70 };
            let target = length.clamp(0.32, max_radius);
            if length > 0.0001 {
                let scale = target / length;
                x *= scale;
                y *= scale;
            } else {
                y = -0.56;
            }
            let item = meta.get(index).copied().unwrap_or_else(sample::home_meta);
            DialLabel {
                code: SharedString::from(item.code),
                time: SharedString::from(city.time.as_str()),
                x,
                y,
                angle: (item.bearing + rotation).rem_euclid(360.0),
                selected: selected == Some(index),
                city_index: i32::try_from(index).unwrap_or(i32::MAX),
            }
        })
        .collect()
}

/// Converts the selected city clock, world model and sample weather into Slint values.
pub fn world_view(
    clock: &ClockModel,
    world: &WorldModel,
    selected: Option<usize>,
    rotation: f32,
    hub_time: &str,
) -> WorldViewModel {
    let parts = clock_parts(clock);
    let meta = selected
        .and_then(sample::city_meta)
        .unwrap_or_else(sample::home_meta);
    let city_name = selected
        .and_then(|index| world.cities.get(index))
        .map_or_else(|| "Home".to_owned(), |city| city.name.clone());
    let region = match selected {
        None => "Local time".to_owned(),
        Some(index) => {
            let difference = world
                .cities
                .get(index)
                .map_or(0, |city| city.difference_minutes);
            format!("{} · {}", meta.region, ahead_text(difference))
        }
    };
    WorldViewModel {
        hh: SharedString::from(parts.hh),
        mm: SharedString::from(parts.mm),
        am_pm: SharedString::from(parts.am_pm.to_uppercase()),
        weekday: SharedString::from(clock.weekday.to_uppercase()),
        day: SharedString::from(clock.day.as_str()),
        month: SharedString::from(clock.month.to_uppercase()),
        city: SharedString::from(city_name),
        temp: SharedString::from(format!("{}°", meta.temperature)),
        cond: SharedString::from(sample::condition(meta.mood)),
        mood: SharedString::from(meta.mood),
        region: SharedString::from(region),
        sun: SharedString::from("Sunrise 06:00 AM · sunset 06:00 PM · 12 h"),
        hub_time: SharedString::from(hub_time),
        labels: dial_labels(world, rotation, selected),
        rotation,
        home_selected: selected.is_none(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use glance_core::clock::ClockOptions;
    use glance_core::world::{City, WorldModel};

    fn instant(text: &str) -> glance_core::Timestamp {
        text.parse().unwrap()
    }

    #[test]
    fn clock_parts_pads_hours_and_splits_minutes() {
        let options = ClockOptions {
            twelve_hour: true,
            nepali_digits: false,
        };
        let model =
            ClockModel::from_instant(instant("2026-12-16T12:09:00Z"), "Asia/Kathmandu", options)
                .unwrap();
        let parts = clock_parts(&model);
        assert_eq!(parts.hh, "05");
        assert_eq!(parts.mm, "54");
        assert_eq!(parts.am_pm, "pm");
    }

    #[test]
    fn home_view_localizes_every_number() {
        let options = ClockOptions {
            twelve_hour: true,
            nepali_digits: true,
        };
        let model =
            ClockModel::from_instant(instant("2026-12-16T12:09:00Z"), "Asia/Kathmandu", options)
                .unwrap();
        let view = home_view(&model, sample::home_meta());
        assert_eq!(view.hh.as_str(), "०५");
        assert_eq!(view.mm.as_str(), "५४");
        assert_eq!(view.weekday.as_str(), "WEDNESDAY");
        assert_eq!(view.day.as_str(), "१६");
        assert_eq!(view.month_year.as_str(), "DECEMBER २०२६");
        assert_eq!(view.temp.as_str(), "१८°");
        assert_eq!(view.cond.as_str(), "Haze");
        assert_eq!(view.detail.as_str(), "H २१° · L ९°");
    }

    #[test]
    fn world_view_selected_city_and_home() {
        let cities = sample::sample_cities(6);
        let options = ClockOptions {
            twelve_hour: true,
            nepali_digits: false,
        };
        let at = instant("2026-12-16T12:09:00Z");
        let world = WorldModel::from_instant(at, sample::HOME_ZONE, &cities, options, 0).unwrap();
        let home_clock = ClockModel::from_instant(at, sample::HOME_ZONE, options).unwrap();
        let hub = clock_parts(&home_clock);
        let hub_time = format!("{}:{}", hub.hh, hub.mm);
        let view = world_view(&home_clock, &world, None, 0.0, &hub_time);
        assert_eq!(view.hh.as_str(), "05");
        assert_eq!(view.mm.as_str(), "54");
        assert_eq!(view.am_pm.as_str(), "PM");
        assert_eq!(view.city.as_str(), "Home");
        assert_eq!(view.region.as_str(), "Local time");
        assert_eq!(view.hub_time.as_str(), "05:54");
        assert!(view.home_selected);
        assert_eq!(view.labels.len(), 6);
        assert_eq!(view.labels[0].code.as_str(), "LON");
        assert_eq!(view.labels[0].time.as_str(), "12:09");
        assert_eq!(view.labels[3].time.as_str(), "11:09");

        let london_clock = ClockModel::from_instant(at, &cities[0].zone, options).unwrap();
        let london = world_view(&london_clock, &world, Some(0), 50.0, &hub_time);
        assert_eq!(london.city.as_str(), "London");
        assert_eq!(
            london.region.as_str(),
            "United Kingdom · 5 h 45 min behind Home"
        );
        assert!(london.labels[0].selected);
        assert!(!london.home_selected);
    }

    #[test]
    fn dial_labels_wrap_around_the_pointer() {
        let cities = [
            City {
                name: "London".to_owned(),
                zone: "Europe/London".to_owned(),
            },
            City {
                name: "New York".to_owned(),
                zone: "America/New_York".to_owned(),
            },
        ];
        let options = ClockOptions {
            twelve_hour: true,
            nepali_digits: false,
        };
        let world = WorldModel::from_instant(
            instant("2026-12-16T12:09:00Z"),
            sample::HOME_ZONE,
            &cities,
            options,
            0,
        )
        .unwrap();
        let labels = dial_labels(&world, 50.0, Some(0));
        assert_eq!(labels.len(), 2);
        assert!((labels[0].angle - 0.0).abs() < 1e-4);
        for label in labels {
            assert!((label.x * label.x + label.y * label.y).sqrt() >= 0.45 - 1e-4);
        }
    }

    #[test]
    fn ahead_text_matches_phonebox_wording() {
        assert_eq!(ahead_text(0), "same time as Home");
        assert_eq!(ahead_text(345), "5 h 45 min ahead of Home");
        assert_eq!(ahead_text(-300), "5 h behind Home");
        assert_eq!(ahead_text(15), "15 min ahead of Home");
    }
}
