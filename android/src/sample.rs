//! Fixed sample cities for the desktop preview.

use glance_core::world::City;

/// Home time zone shown by the preview.
pub const HOME_ZONE: &str = "UTC";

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
}
