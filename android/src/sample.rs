//! Fixed sample cities and sample weather for the desktop preview and standalone app.

use glance_core::world::City;

/// Home time zone shown by the preview and standalone app.
pub const HOME_ZONE: &str = "Asia/Kathmandu";

/// Most cities `--cities` accepts.
pub const MAX_CITIES: usize = 12;

/// Cities shown when `--cities` is absent.
pub const DEFAULT_CITIES: usize = 6;

/// Public city names and their IANA zones; first six are the A1 sample set.
const SAMPLE_CITIES: [(&str, &str); MAX_CITIES] = [
    ("London", "Europe/London"),
    ("New York", "America/New_York"),
    ("Tokyo", "Asia/Tokyo"),
    ("Sydney", "Australia/Sydney"),
    ("Kathmandu", "Asia/Kathmandu"),
    (
        "Llanfairpwllgwyngyllgogerychwyrndrobwllllantysiliogogogoch",
        "Europe/London",
    ),
    ("Lisbon", "Europe/Lisbon"),
    ("Reykjavik", "Atlantic/Reykjavik"),
    ("Dublin", "Europe/Dublin"),
    ("Paris", "Europe/Paris"),
    ("Auckland", "Pacific/Auckland"),
    ("Honolulu", "Pacific/Honolulu"),
];

/// Display metadata for a sample city or Home.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CityMeta {
    /// Three-letter dial code.
    pub code: &'static str,
    /// Compass bearing from Home in degrees clockwise from north.
    pub bearing: f32,
    /// Region shown on the city line.
    pub region: &'static str,
    /// Sample weather mood.
    pub mood: &'static str,
    /// Sample current temperature in Celsius.
    pub temperature: i32,
    /// Sample daily high.
    pub high: i32,
    /// Sample daily low.
    pub low: i32,
}

const SAMPLE_META: [CityMeta; MAX_CITIES] = [
    CityMeta {
        code: "LON",
        bearing: 310.0,
        region: "United Kingdom",
        mood: "partly",
        temperature: 9,
        high: 11,
        low: 6,
    },
    CityMeta {
        code: "NYC",
        bearing: 345.0,
        region: "United States",
        mood: "clear",
        temperature: 8,
        high: 12,
        low: 2,
    },
    CityMeta {
        code: "TYO",
        bearing: 55.0,
        region: "Japan",
        mood: "partly",
        temperature: 12,
        high: 15,
        low: 8,
    },
    CityMeta {
        code: "SYD",
        bearing: 130.0,
        region: "Australia",
        mood: "clear",
        temperature: 24,
        high: 28,
        low: 19,
    },
    CityMeta {
        code: "KTM",
        bearing: 85.0,
        region: "Nepal",
        mood: "haze",
        temperature: 18,
        high: 21,
        low: 9,
    },
    CityMeta {
        code: "LLA",
        bearing: 270.0,
        region: "United Kingdom",
        mood: "overcast",
        temperature: 4,
        high: 6,
        low: 1,
    },
    CityMeta {
        code: "LIS",
        bearing: 280.0,
        region: "Portugal",
        mood: "clear",
        temperature: 14,
        high: 17,
        low: 10,
    },
    CityMeta {
        code: "REY",
        bearing: 250.0,
        region: "Iceland",
        mood: "overcast",
        temperature: 0,
        high: 2,
        low: -3,
    },
    CityMeta {
        code: "DUB",
        bearing: 295.0,
        region: "Ireland",
        mood: "drizzle",
        temperature: 6,
        high: 8,
        low: 3,
    },
    CityMeta {
        code: "PAR",
        bearing: 200.0,
        region: "France",
        mood: "partly",
        temperature: 7,
        high: 10,
        low: 4,
    },
    CityMeta {
        code: "AKL",
        bearing: 160.0,
        region: "New Zealand",
        mood: "clear",
        temperature: 21,
        high: 24,
        low: 16,
    },
    CityMeta {
        code: "HNL",
        bearing: 20.0,
        region: "United States",
        mood: "partly",
        temperature: 27,
        high: 29,
        low: 23,
    },
];

/// Returns the Home metadata shown on both pages.
pub fn home_meta() -> CityMeta {
    CityMeta {
        code: "HOME",
        bearing: 0.0,
        region: "Local time",
        mood: "haze",
        temperature: 18,
        high: 21,
        low: 9,
    }
}

/// Returns metadata for a sample city index.
pub fn city_meta(index: usize) -> Option<CityMeta> {
    SAMPLE_META.get(index).copied()
}

/// Readable condition for a weather mood.
pub fn condition(mood: &str) -> &'static str {
    match mood {
        "clear" => "Clear",
        "partly" => "Partly cloudy",
        "overcast" => "Overcast",
        "haze" => "Haze",
        "fog" => "Fog",
        "drizzle" => "Drizzle",
        "rain" => "Rain",
        "snow" => "Snow",
        "storm" => "Storm",
        _ => "",
    }
}

/// Returns the first `count` sample cities.
pub fn sample_cities(count: usize) -> Vec<City> {
    SAMPLE_CITIES
        .iter()
        .take(count)
        .map(|&(name, zone)| City {
            name: name.to_owned(),
            zone: zone.to_owned(),
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn first_six_match_the_brief() {
        let cities = sample_cities(DEFAULT_CITIES);
        assert_eq!(cities.len(), 6);
        assert_eq!(cities[0].name, "London");
        assert_eq!(cities[1].name, "New York");
        assert_eq!(cities[2].name, "Tokyo");
        assert_eq!(cities[3].name, "Sydney");
        assert_eq!(cities[4].name, "Kathmandu");
        assert!(cities[5].name.len() > 40);
        assert_eq!(cities[5].zone, "Europe/London");
    }

    #[test]
    fn extended_list_has_at_least_four_cities_at_the_same_time_in_january() {
        let cities = sample_cities(MAX_CITIES);
        assert_eq!(cities.len(), 12);
        let instant: glance_core::Timestamp = "2026-01-15T12:00:00Z".parse().unwrap();
        let options = glance_core::clock::ClockOptions::default();
        let model =
            glance_core::world::WorldModel::from_instant(instant, HOME_ZONE, &cities, options, 0)
                .unwrap();
        let shared = model
            .cities
            .iter()
            .filter(|city| city.time == "12:00")
            .count();
        assert!(shared >= 4, "only {shared} cities share noon");
        assert!(model.marks.iter().any(|mark| mark.cities.len() >= 4));
    }

    #[test]
    fn asking_for_more_than_available_does_not_panic() {
        assert_eq!(sample_cities(50).len(), MAX_CITIES);
        assert_eq!(sample_cities(0).len(), 0);
    }

    #[test]
    fn every_sample_city_has_metadata() {
        assert_eq!(home_meta().code, "HOME");
        for index in 0..MAX_CITIES {
            let meta = city_meta(index).unwrap();
            assert_eq!(meta.code.len(), 3);
            assert!(meta.bearing >= 0.0 && meta.bearing < 360.0);
            assert!(!condition(meta.mood).is_empty());
        }
        assert_eq!(city_meta(MAX_CITIES), None);
        assert_eq!(condition("haze"), "Haze");
    }
}
