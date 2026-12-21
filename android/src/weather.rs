//! Real weather for saved places: cache, background refresh and stale/missing presentation.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};

use glance_weather::{CachedWeather, Place as WeatherPlace, fetch_weather, now_unix_seconds};

use crate::places::Place;
use crate::storage::write_atomic;

/// Weather file inside the app's private data directory.
pub const CACHE_FILE: &str = "weather.json";
/// A failed refresh is retried after this many seconds, without hammering offline networks.
pub const RETRY_SECONDS: i64 = 5 * 60;

/// Slint-ready weather values for one place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WeatherDisplay {
    /// Temperature text such as `18°`, or `–` when missing.
    pub temp: String,
    /// Rounded temperature in Celsius, when available.
    pub temperature: Option<i32>,
    /// Today's high in Celsius, when available.
    pub high: Option<i32>,
    /// Today's low in Celsius, when available.
    pub low: Option<i32>,
    /// Readable condition such as `Partly cloudy`, or `No data` when missing.
    pub cond: String,
    /// Weather mood key for the line icon; empty when missing.
    pub mood: String,
    /// Current WMO weather code when the provider supplied one.
    pub weather_code: Option<u32>,
    /// Phase from the provider's local observation time and sun times, when known.
    pub phase: Option<String>,
    /// Sunrise/sunset/daylight line.
    pub sun: String,
    /// True when the forecast is within its 30 minute lifetime.
    pub fresh: bool,
    /// True when the forecast is cached but older than its lifetime.
    pub stale: bool,
    /// True when no forecast is cached for this place.
    pub missing: bool,
    /// Short age such as `12 min`, empty while fresh or missing.
    pub age_text: String,
    /// Day/night flag from the provider when available.
    pub is_day: Option<bool>,
}

impl WeatherDisplay {
    /// Missing weather: placeholders, never a made-up temperature.
    pub fn missing() -> Self {
        Self {
            temp: "–".to_owned(),
            temperature: None,
            high: None,
            low: None,
            cond: "No data".to_owned(),
            mood: String::new(),
            weather_code: None,
            phase: None,
            sun: "Sunrise – · sunset –".to_owned(),
            fresh: false,
            stale: false,
            missing: true,
            age_text: String::new(),
            is_day: None,
        }
    }
}

/// Converts a saved place into the shared weather crate's place type.
pub fn to_weather_place(place: &Place) -> WeatherPlace {
    WeatherPlace::new(
        place.id.clone(),
        place.name.clone(),
        place.region.clone(),
        place.zone.clone(),
        place.latitude,
        place.longitude,
    )
}

/// Builds the weather display for one saved place at `now_seconds`.
pub fn display_for(
    cache: &HashMap<String, CachedWeather>,
    place: &Place,
    now_seconds: i64,
) -> WeatherDisplay {
    let weather_place = to_weather_place(place);
    let entry = cache
        .get(&place.id)
        .filter(|entry| entry.matches(&weather_place));
    let Some(entry) = entry else {
        return WeatherDisplay::missing();
    };
    let weather = &entry.weather;
    let fresh = entry.is_fresh(now_seconds);
    let stale = !fresh;
    let sunrise = weather
        .sunrise
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .map(format_time_12h);
    let sunset = weather
        .sunset
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .map(format_time_12h);
    let sun = match (&sunrise, &sunset) {
        (Some(rise), Some(set)) => {
            let daylight = daylight_text(
                weather.sunrise.as_deref().unwrap_or_default(),
                weather.sunset.as_deref().unwrap_or_default(),
            )
            .map_or_else(String::new, |text| format!(" · {text}"));
            format!("Sunrise {rise} · sunset {set}{daylight}")
        }
        (Some(rise), None) => format!("Sunrise {rise} · sunset –"),
        (None, Some(set)) => format!("Sunrise – · sunset {set}"),
        (None, None) => "Sunrise – · sunset –".to_owned(),
    };
    let age = entry.age_seconds(now_seconds);
    WeatherDisplay {
        temp: format!("{}°", weather.temperature_rounded()),
        temperature: Some(weather.temperature_rounded()),
        high: weather.high_rounded(),
        low: weather.low_rounded(),
        cond: weather.condition().to_owned(),
        mood: weather.mood.clone(),
        weather_code: weather.weather_code,
        phase: weather.phase().map(str::to_owned),
        sun,
        fresh,
        stale,
        missing: false,
        age_text: if stale { age_text(age) } else { String::new() },
        is_day: Some(weather.is_day),
    }
}

/// Formats an Open-Meteo `HH:MM` time as the PhoneBox `HH:MM AM` style.
pub fn format_time_12h(raw: &str) -> String {
    let trimmed = raw.trim();
    let Some((hour_text, minute_text)) = trimmed.split_once(':') else {
        return trimmed.to_owned();
    };
    let Ok(hour) = hour_text.parse::<u32>() else {
        return trimmed.to_owned();
    };
    let Ok(minute) = minute_text.parse::<u32>() else {
        return trimmed.to_owned();
    };
    if hour > 23 || minute > 59 {
        return trimmed.to_owned();
    }
    let (hour12, suffix) = match hour {
        0 => (12, "AM"),
        1..=11 => (hour, "AM"),
        12 => (12, "PM"),
        _ => (hour - 12, "PM"),
    };
    format!("{hour12:02}:{minute:02} {suffix}")
}

fn daylight_minutes(sunrise: &str, sunset: &str) -> Option<u32> {
    let parse = |text: &str| -> Option<u32> {
        let (hours, minutes) = text.trim().split_once(':')?;
        let hours = hours.parse::<u32>().ok()?;
        let minutes = minutes.parse::<u32>().ok()?;
        if hours > 23 || minutes > 59 {
            return None;
        }
        Some(hours * 60 + minutes)
    };
    let rise = parse(sunrise)?;
    let set = parse(sunset)?;
    let difference = if set >= rise {
        set - rise
    } else {
        set + 24 * 60 - rise
    };
    Some(difference)
}

/// Formats the sunrise-to-sunset span such as `10 h 24 min`.
pub fn daylight_text(sunrise: &str, sunset: &str) -> Option<String> {
    let minutes = daylight_minutes(sunrise, sunset)?;
    let hours = minutes / 60;
    let rest = minutes % 60;
    Some(match (hours, rest) {
        (0, mins) => format!("{mins} min"),
        (hours, 0) => format!("{hours} h"),
        (hours, mins) => format!("{hours} h {mins} min"),
    })
}

fn age_text(seconds: i64) -> String {
    let seconds = seconds.max(0);
    if seconds < 60 {
        "just now".to_owned()
    } else if seconds < 3_600 {
        format!("{} min", (seconds / 60).max(1))
    } else if seconds < 86_400 {
        format!("{} h", seconds / 3_600)
    } else {
        format!("{} d", seconds / 86_400)
    }
}

/// Reads the cached forecasts for all saved places.
pub fn load_cache(path: Option<&Path>) -> HashMap<String, CachedWeather> {
    let mut cache = HashMap::new();
    let Some(path) = path else {
        return cache;
    };
    let Ok(text) = fs::read_to_string(path) else {
        return cache;
    };
    let Ok(entries) = serde_json::from_str::<Vec<CachedWeather>>(&text) else {
        return cache;
    };
    for entry in entries {
        match cache.get(&entry.place_id) {
            Some(existing) if existing.fetched_at > entry.fetched_at => {
                continue;
            }
            _ => {
                cache.insert(entry.place_id.clone(), entry);
            }
        }
    }
    cache
}

/// Saves the weather cache atomically, ignoring storage errors with a log line.
pub fn save_cache(path: Option<&Path>, cache: &HashMap<String, CachedWeather>) {
    let Some(path) = path else {
        return;
    };
    let mut entries: Vec<&CachedWeather> = cache.values().collect();
    entries.sort_by(|first, second| first.place_id.cmp(&second.place_id));
    match serde_json::to_string_pretty(&entries) {
        Ok(text) => {
            if let Err(error) = write_atomic(path, &text) {
                eprintln!("Glance: could not save weather cache: {error}");
            }
        }
        Err(error) => eprintln!("Glance: could not encode weather cache: {error}"),
    }
}

/// One result coming back from a background weather refresh.
#[derive(Debug)]
pub struct WeatherUpdate {
    /// Saved place id the result belongs to.
    pub place_id: String,
    /// Fresh cache entry, or a readable error when both providers failed.
    pub result: Result<CachedWeather, String>,
}

/// Fetches each place with coordinates on its own background thread and returns a channel of results.
///
/// Network calls stay off the UI thread. The returned receiver is polled on the UI thread.
pub fn spawn_fetch(places: Vec<Place>) -> Receiver<WeatherUpdate> {
    let (sender, receiver) = channel();
    let places: Vec<Place> = places.into_iter().filter(Place::has_coordinates).collect();
    if places.is_empty() {
        drop(sender);
        return receiver;
    }
    std::thread::spawn(move || {
        std::thread::scope(|scope| {
            for place in places {
                let sender = sender.clone();
                scope.spawn(move || {
                    let weather_place = to_weather_place(&place);
                    let result = fetch_weather(&weather_place)
                        .map(|fetched| {
                            CachedWeather::new(
                                &weather_place,
                                fetched.source,
                                fetched.weather,
                                now_unix_seconds(),
                            )
                        })
                        .map_err(|error| error.to_string());
                    let _ = sender.send(WeatherUpdate {
                        place_id: place.id.clone(),
                        result,
                    });
                });
            }
        });
    });
    receiver
}

/// Applies a background result to the cache; returns true when a forecast was stored.
pub fn apply_update(cache: &mut HashMap<String, CachedWeather>, update: WeatherUpdate) -> bool {
    match update.result {
        Ok(entry) => {
            cache.insert(update.place_id, entry);
            true
        }
        Err(error) => {
            eprintln!("Glance: weather for {} failed: {error}", update.place_id);
            false
        }
    }
}

/// True when any place with coordinates is missing or older than the refresh interval.
pub fn any_needs_refresh(
    cache: &HashMap<String, CachedWeather>,
    places: &[Place],
    now_seconds: i64,
    interval_seconds: i64,
) -> bool {
    places
        .iter()
        .filter(|place| place.has_coordinates())
        .any(|place| {
            let display = display_for(cache, place, now_seconds);
            display.missing
                || now_seconds
                    .saturating_sub(cache.get(&place.id).map_or(0, |entry| entry.fetched_at))
                    >= interval_seconds
        })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use glance_weather::{WEATHER_TTL_SECONDS, parse_open_meteo, parse_wttr};

    fn place() -> Place {
        crate::places::default_places().remove(0)
    }

    fn cached_from_json(place: &Place, body: &str, fetched_at: i64) -> CachedWeather {
        let weather = parse_open_meteo(body).unwrap();
        CachedWeather::new(&to_weather_place(place), "open-meteo", weather, fetched_at)
    }

    const LONDON_BODY: &str = r#"{
        "current": {"temperature_2m": 7.6, "is_day": 1, "precipitation": 0.4, "weather_code": 61},
        "daily": {
            "weather_code": [61],
            "temperature_2m_max": [9.4],
            "temperature_2m_min": [3.2],
            "sunrise": ["2026-12-16T07:55"],
            "sunset": ["2026-12-16T15:55"]
        },
        "hourly": {"time": ["2026-12-16T14:00"], "precipitation_probability": [70], "precipitation": [0.4]}
    }"#;

    #[test]
    fn fresh_weather_uses_the_city_forecast_and_its_sun_times() {
        let london = place();
        let mut cache = HashMap::new();
        cache.insert(
            london.id.clone(),
            cached_from_json(&london, LONDON_BODY, 1_000),
        );
        let display = display_for(&cache, &london, 1_000 + 600);
        assert!(display.fresh);
        assert!(!display.stale);
        assert!(!display.missing);
        assert_eq!(display.temp.as_str(), "8°");
        assert_eq!(display.temperature, Some(8));
        assert_eq!(display.high, Some(9));
        assert_eq!(display.low, Some(3));
        assert_eq!(display.cond.as_str(), "Rain");
        assert_eq!(display.mood.as_str(), "rain");
        assert_eq!(
            display.sun.as_str(),
            "Sunrise 07:55 AM · sunset 03:55 PM · 8 h"
        );
        assert_eq!(display.is_day, Some(true));
    }

    #[test]
    fn city_weather_is_not_reused_for_another_city() {
        let places = crate::places::default_places();
        let london = &places[0];
        let sydney = &places[3];
        let sydney_body = r#"{
            "current": {"temperature_2m": 25.2, "is_day": 1, "precipitation": 0.0, "weather_code": 0},
            "daily": {
                "weather_code": [0],
                "temperature_2m_max": [28.0],
                "temperature_2m_min": [19.0],
                "sunrise": ["2026-12-16T05:42"],
                "sunset": ["2026-12-16T20:05"]
            }
        }"#;
        let home = crate::places::home_place();
        let home_body = r#"{
            "current": {"temperature_2m": 18.0, "is_day": 1, "precipitation": 0.0, "weather_code": 3},
            "daily": {
                "weather_code": [3],
                "temperature_2m_max": [21.0],
                "temperature_2m_min": [9.0],
                "sunrise": ["2026-12-16T06:50"],
                "sunset": ["2026-12-16T17:14"]
            }
        }"#;
        let mut cache = HashMap::new();
        cache.insert(home.id.clone(), cached_from_json(&home, home_body, 1_000));
        cache.insert(
            london.id.clone(),
            cached_from_json(london, LONDON_BODY, 1_000),
        );
        cache.insert(
            sydney.id.clone(),
            cached_from_json(sydney, sydney_body, 1_000),
        );
        let london_display = display_for(&cache, london, 1_200);
        let sydney_display = display_for(&cache, sydney, 1_200);
        let home_display = display_for(&cache, &home, 1_200);
        assert_eq!(london_display.temp.as_str(), "8°");
        assert_eq!(london_display.cond.as_str(), "Rain");
        assert_eq!(sydney_display.temp.as_str(), "25°");
        assert_eq!(sydney_display.cond.as_str(), "Clear");
        assert_eq!(home_display.temp.as_str(), "18°");
        assert_eq!(home_display.cond.as_str(), "Overcast");
        // A city with no forecast of its own never borrows Home's numbers.
        let new_york = &places[1];
        let missing = display_for(&cache, new_york, 1_200);
        assert!(missing.missing);
        assert_eq!(missing.temp.as_str(), "–");
        assert_eq!(missing.cond.as_str(), "No data");
        assert_eq!(missing.sun.as_str(), "Sunrise – · sunset –");
        assert_eq!(missing.mood.as_str(), "");
    }

    #[test]
    fn requests_use_each_places_own_coordinates() {
        let places = crate::places::default_places();
        let london = to_weather_place(&places[0]);
        let sydney = to_weather_place(&places[3]);
        assert_eq!(london.rounded_coordinates(), (51.5, -0.1));
        assert_eq!(sydney.rounded_coordinates(), (-33.9, 151.2));
        let london_url = glance_weather::open_meteo_url(&london);
        let sydney_url = glance_weather::open_meteo_url(&sydney);
        assert!(london_url.contains("latitude=51.50&longitude=-0.10"));
        assert!(sydney_url.contains("latitude=-33.90&longitude=151.20"));
        assert_ne!(london_url, sydney_url);
    }

    #[test]
    fn old_weather_is_marked_stale_with_age_never_live() {
        let london = place();
        let mut cache = HashMap::new();
        cache.insert(
            london.id.clone(),
            cached_from_json(&london, LONDON_BODY, 1_000),
        );
        let now = 1_000 + WEATHER_TTL_SECONDS + 12 * 60;
        let display = display_for(&cache, &london, now);
        assert!(!display.fresh);
        assert!(display.stale);
        assert!(!display.missing);
        assert_eq!(display.temp.as_str(), "8°");
        assert_eq!(display.age_text.as_str(), "42 min");
    }

    #[test]
    fn wttr_fallback_without_sun_times_shows_placeholders() {
        let london = place();
        let body = r#"{
            "current_condition": [{"temp_C": "5", "weatherCode": "113", "weatherDesc": [{"value": "Clear"}], "precipMM": "0.0"}],
            "weather": [{"maxtempC": "7", "mintempC": "1", "hourly": []}]
        }"#;
        let weather = parse_wttr(body).unwrap();
        let entry = CachedWeather::new(&to_weather_place(&london), "wttr.in", weather, 2_000);
        let mut cache = HashMap::new();
        cache.insert(london.id.clone(), entry);
        let display = display_for(&cache, &london, 2_100);
        assert_eq!(display.temp.as_str(), "5°");
        assert_eq!(display.cond.as_str(), "Clear");
        assert_eq!(display.sun.as_str(), "Sunrise – · sunset –");
    }

    #[test]
    fn time_and_daylight_formatting_matches_phonebox() {
        assert_eq!(format_time_12h("00:05"), "12:05 AM");
        assert_eq!(format_time_12h("12:00"), "12:00 PM");
        assert_eq!(format_time_12h("15:55"), "03:55 PM");
        assert_eq!(format_time_12h("bad"), "bad");
        assert_eq!(daylight_text("07:55", "15:55").as_deref(), Some("8 h"));
        assert_eq!(
            daylight_text("06:50", "17:14").as_deref(),
            Some("10 h 24 min")
        );
        assert_eq!(daylight_text("22:00", "02:00").as_deref(), Some("4 h"));
    }

    #[test]
    fn cache_round_trips_and_refresh_check_detects_missing_and_stale() {
        let directory = std::env::temp_dir().join(format!(
            "glance-weather-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |value| value.as_nanos())
        ));
        let path = directory.join(CACHE_FILE);
        let places = crate::places::default_places();
        let mut cache = HashMap::new();
        cache.insert(
            places[0].id.clone(),
            cached_from_json(&places[0], LONDON_BODY, 1_000),
        );
        save_cache(Some(&path), &cache);
        let loaded = load_cache(Some(&path));
        assert_eq!(
            loaded
                .get(&places[0].id)
                .map(|entry| entry.weather.temperature_rounded()),
            Some(8)
        );
        assert!(!any_needs_refresh(
            &loaded,
            &places[..1],
            1_100,
            WEATHER_TTL_SECONDS
        ));
        assert!(any_needs_refresh(
            &loaded,
            &places[..1],
            1_000 + WEATHER_TTL_SECONDS,
            WEATHER_TTL_SECONDS
        ));
        assert!(any_needs_refresh(
            &loaded,
            &places[..2],
            1_100,
            WEATHER_TTL_SECONDS
        ));
        let _ = fs::remove_dir_all(directory);
    }
}
