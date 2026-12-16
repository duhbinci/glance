//! Slint-ready World clock model backed by saved places and their per-city weather.

use glance_core::clock::ClockModel;
use glance_core::world::WorldModel;
use slint::SharedString;

use crate::model::clock_parts;
use crate::places::{self, Place};
use crate::ui::DialLabel;
use crate::weather::WeatherDisplay;

/// Values for the World clock page.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldView {
    pub hh: SharedString,
    pub mm: SharedString,
    pub am_pm: SharedString,
    pub weekday: SharedString,
    pub day: SharedString,
    pub month: SharedString,
    pub city: SharedString,
    pub temp: SharedString,
    pub cond: SharedString,
    pub mood: SharedString,
    pub region: SharedString,
    pub sun: SharedString,
    pub hub_time: SharedString,
    pub labels: Vec<DialLabel>,
    pub rotation: f32,
    pub home_selected: bool,
    pub scene: SharedString,
    pub stale: bool,
    pub missing: bool,
    pub age: SharedString,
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

/// Builds compass city labels from place metadata, separating overlapping labels.
pub fn dial_labels(
    world: &WorldModel,
    places: &[Place],
    rotation: f32,
    selected: Option<usize>,
) -> Vec<DialLabel> {
    let count = world.cities.len();
    let mut points: Vec<(f32, f32)> = Vec::with_capacity(count);
    let mut meta: Vec<Place> = Vec::with_capacity(count);
    for index in 0..count {
        let item = places
            .get(index)
            .cloned()
            .unwrap_or_else(places::home_place);
        let angle = (item.bearing + rotation).to_radians();
        points.push((angle.sin() * 0.56, -angle.cos() * 0.56));
        meta.push(item);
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
            let item = meta.get(index).cloned().unwrap_or_else(places::home_place);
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

/// Builds the World clock view for the selected city, using saved places and its weather.
#[allow(clippy::too_many_arguments)]
pub fn world_view(
    clock: &ClockModel,
    world: &WorldModel,
    places: &[Place],
    home: &Place,
    weather: &WeatherDisplay,
    selected: Option<usize>,
    rotation: f32,
    hub_time: &str,
) -> WorldView {
    let parts = clock_parts(clock);
    let meta = places::place_or_home(places, home, selected);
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
    let age = if weather.stale {
        if weather.age_text.is_empty() {
            "old".to_owned()
        } else {
            format!("old · {}", weather.age_text)
        }
    } else {
        String::new()
    };
    WorldView {
        hh: SharedString::from(parts.hh),
        mm: SharedString::from(parts.mm),
        am_pm: SharedString::from(parts.am_pm.to_uppercase()),
        weekday: SharedString::from(clock.weekday.to_uppercase()),
        day: SharedString::from(clock.day.as_str()),
        month: SharedString::from(clock.month.to_uppercase()),
        city: SharedString::from(city_name),
        temp: SharedString::from(weather.temp.clone()),
        cond: SharedString::from(weather.cond.clone()),
        mood: SharedString::from(weather.mood.clone()),
        region: SharedString::from(region),
        sun: SharedString::from(weather.sun.clone()),
        hub_time: SharedString::from(hub_time),
        labels: dial_labels(world, places, rotation, selected),
        rotation,
        home_selected: selected.is_none(),
        scene: SharedString::from(meta.scene),
        stale: weather.stale,
        missing: weather.missing,
        age: SharedString::from(age),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use glance_core::Timestamp;
    use glance_core::clock::ClockOptions;
    use glance_core::world::WorldModel;

    fn instant(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    const OPTIONS: ClockOptions = ClockOptions {
        twelve_hour: true,
        nepali_digits: false,
    };

    fn weather_display(
        temp: &str,
        cond: &str,
        mood: &str,
        sun: &str,
        stale: bool,
        missing: bool,
    ) -> WeatherDisplay {
        WeatherDisplay {
            temp: temp.to_owned(),
            temperature: None,
            high: None,
            low: None,
            cond: cond.to_owned(),
            mood: mood.to_owned(),
            weather_code: None,
            phase: None,
            sun: sun.to_owned(),
            fresh: !stale && !missing,
            stale,
            missing,
            age_text: if stale {
                "12 min".to_owned()
            } else {
                String::new()
            },
            is_day: Some(true),
        }
    }

    #[test]
    fn world_view_uses_real_weather_scene_and_sun_times() {
        let places = places::default_places();
        let home = places::home_place();
        let cities: Vec<_> = places.iter().map(Place::city).collect();
        let at = instant("2026-12-16T12:09:00Z");
        let world =
            WorldModel::from_instant(at, crate::sample::HOME_ZONE, &cities, OPTIONS, 0).unwrap();
        let weather = weather_display(
            "8°",
            "Rain",
            "rain",
            "Sunrise 07:55 AM · sunset 03:55 PM · 8 h",
            false,
            false,
        );
        let london_clock = ClockModel::from_instant(at, &cities[0].zone, OPTIONS).unwrap();
        let view = world_view(
            &london_clock,
            &world,
            &places,
            &home,
            &weather,
            Some(0),
            0.0,
            "05:54",
        );
        assert_eq!(view.city.as_str(), "London");
        assert_eq!(view.temp.as_str(), "8°");
        assert_eq!(view.cond.as_str(), "Rain");
        assert_eq!(view.scene.as_str(), "london");
        assert_eq!(
            view.sun.as_str(),
            "Sunrise 07:55 AM · sunset 03:55 PM · 8 h"
        );
        assert_eq!(view.labels[0].code.as_str(), "LON");
        assert!(view.labels[0].selected);
        assert!(!view.stale && !view.missing);
        assert_eq!(view.age.as_str(), "");

        let sydney_clock = ClockModel::from_instant(at, &cities[3].zone, OPTIONS).unwrap();
        let sydney = world_view(
            &sydney_clock,
            &world,
            &places,
            &home,
            &weather_display(
                "22°",
                "Clear",
                "clear",
                "Sunrise 05:42 AM · sunset 08:05 PM · 14 h 23 min",
                false,
                false,
            ),
            Some(3),
            0.0,
            "05:54",
        );
        assert_eq!(sydney.city.as_str(), "Sydney");
        assert_eq!(sydney.scene.as_str(), "sydney");
        assert_eq!(sydney.temp.as_str(), "22°");

        let tokyo_clock = ClockModel::from_instant(at, &cities[2].zone, OPTIONS).unwrap();
        let tokyo = world_view(
            &tokyo_clock,
            &world,
            &places,
            &home,
            &WeatherDisplay::missing(),
            Some(2),
            0.0,
            "05:54",
        );
        assert_eq!(tokyo.scene.as_str(), "generic");
        assert!(tokyo.missing);
        assert_eq!(tokyo.temp.as_str(), "–");
        assert_eq!(tokyo.cond.as_str(), "No data");
        assert_eq!(tokyo.mood.as_str(), "");
        assert_eq!(tokyo.sun.as_str(), "Sunrise – · sunset –");
    }

    #[test]
    fn stale_weather_keeps_the_value_but_marks_it_old() {
        let places = places::default_places();
        let home = places::home_place();
        let cities: Vec<_> = places.iter().map(Place::city).collect();
        let at = instant("2026-12-16T12:09:00Z");
        let world =
            WorldModel::from_instant(at, crate::sample::HOME_ZONE, &cities, OPTIONS, 0).unwrap();
        let clock = ClockModel::from_instant(at, &cities[0].zone, OPTIONS).unwrap();
        let weather = weather_display("8°", "Rain", "rain", "Sunrise – · sunset –", true, false);
        let view = world_view(
            &clock,
            &world,
            &places,
            &home,
            &weather,
            Some(0),
            0.0,
            "05:54",
        );
        assert!(view.stale);
        assert_eq!(view.temp.as_str(), "8°");
        assert_eq!(view.age.as_str(), "old · 12 min");
    }

    #[test]
    fn saved_place_metadata_drives_dial_and_weather() {
        let text = "Madeville|Etc/UTC|MDV|Testland|90|london|12.5|-3.2\n";
        let places = places::parse_places(text);
        let home = places::home_place();
        let cities: Vec<_> = places.iter().map(Place::city).collect();
        let at = instant("2026-12-16T12:09:00Z");
        let options = ClockOptions {
            twelve_hour: false,
            nepali_digits: false,
        };
        let world =
            WorldModel::from_instant(at, crate::sample::HOME_ZONE, &cities, options, 0).unwrap();
        let clock = ClockModel::from_instant(at, &cities[0].zone, options).unwrap();
        let view = world_view(
            &clock,
            &world,
            &places,
            &home,
            &weather_display("11°", "Rain", "rain", "Sunrise – · sunset –", false, false),
            Some(0),
            10.0,
            "17:54",
        );
        assert_eq!(view.city.as_str(), "Madeville");
        assert_eq!(view.temp.as_str(), "11°");
        assert_eq!(view.cond.as_str(), "Rain");
        assert_eq!(view.scene.as_str(), "london");
        assert_eq!(view.labels[0].code.as_str(), "MDV");
        assert!((view.labels[0].angle - 100.0).abs() < 1e-4);
        assert_eq!(view.region.as_str(), "Testland · 5 h 45 min behind Home");
    }

    #[test]
    fn home_uses_generic_scene_and_local_time() {
        let places = places::default_places();
        let home = places::home_place();
        let cities: Vec<_> = places.iter().map(Place::city).collect();
        let at = instant("2026-12-16T12:09:00Z");
        let world =
            WorldModel::from_instant(at, crate::sample::HOME_ZONE, &cities, OPTIONS, 0).unwrap();
        let clock = ClockModel::from_instant(at, crate::sample::HOME_ZONE, OPTIONS).unwrap();
        let view = world_view(
            &clock,
            &world,
            &places,
            &home,
            &WeatherDisplay::missing(),
            None,
            0.0,
            "05:54",
        );
        assert_eq!(view.city.as_str(), "Home");
        assert_eq!(view.region.as_str(), "Local time");
        assert_eq!(view.scene.as_str(), "generic");
        assert!(view.home_selected);
        assert!(view.missing);
    }
}
