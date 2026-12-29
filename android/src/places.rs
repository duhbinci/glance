//! Saved World clock places and their local settings file.
//!
//! Each saved place carries the city identity, time zone, dial presentation and coordinates
//! used for real weather. Weather is never stored here: it comes from the weather cache and
//! is shown as a placeholder or marked old when it is missing or stale.

use std::fmt;
use std::fs;
use std::io;
use std::path::Path;

use glance_core::world::City;

use crate::storage::write_atomic;

const SETTINGS_HEADER: &str =
    "# Glance places v2: name|zone|code|region|bearing|scene|latitude|longitude";

#[derive(Clone, Debug, PartialEq)]
struct DefaultPlace {
    name: &'static str,
    zone: &'static str,
    code: &'static str,
    region: &'static str,
    bearing: f32,
    scene: &'static str,
    latitude: f64,
    longitude: f64,
}

/// Cities outside the defaults with their own skyline: name, zone, dial label and scene.
const CITY_ART: [(&str, &str, &str, &str); 6] = [
    ("Copenhagen", "Europe/Copenhagen", "CPH", "copenhagen"),
    ("Hong Kong", "Asia/Hong_Kong", "HKG", "hongkong"),
    ("Bangkok", "Asia/Bangkok", "BKK", "bangkok"),
    ("Madrid", "Europe/Madrid", "MAD", "madrid"),
    ("Coral Gables", "America/New_York", "CGB", "coralgables"),
    ("Fairfax", "America/New_York", "FFX", "fairfax"),
];

const DEFAULT_PLACES: [DefaultPlace; 12] = [
    DefaultPlace {
        name: "London",
        zone: "Europe/London",
        code: "LON",
        region: "United Kingdom",
        bearing: 310.0,
        scene: "london",
        latitude: 51.5,
        longitude: -0.1,
    },
    DefaultPlace {
        name: "New York",
        zone: "America/New_York",
        code: "NYC",
        region: "United States",
        bearing: 345.0,
        scene: "generic",
        latitude: 40.7,
        longitude: -74.0,
    },
    DefaultPlace {
        name: "Tokyo",
        zone: "Asia/Tokyo",
        code: "TYO",
        region: "Japan",
        bearing: 55.0,
        scene: "generic",
        latitude: 35.7,
        longitude: 139.7,
    },
    DefaultPlace {
        name: "Sydney",
        zone: "Australia/Sydney",
        code: "SYD",
        region: "Australia",
        bearing: 130.0,
        scene: "sydney",
        latitude: -33.9,
        longitude: 151.2,
    },
    DefaultPlace {
        name: "Kathmandu",
        zone: "Asia/Kathmandu",
        code: "KTM",
        region: "Nepal",
        bearing: 85.0,
        scene: "generic",
        latitude: 27.7,
        longitude: 85.3,
    },
    DefaultPlace {
        name: "Llanfairpwllgwyngyllgogerychwyrndrobwllllantysiliogogogoch",
        zone: "Europe/London",
        code: "LLA",
        region: "United Kingdom",
        bearing: 270.0,
        scene: "generic",
        latitude: 53.2,
        longitude: -4.2,
    },
    DefaultPlace {
        name: "Lisbon",
        zone: "Europe/Lisbon",
        code: "LIS",
        region: "Portugal",
        bearing: 280.0,
        scene: "generic",
        latitude: 38.7,
        longitude: -9.1,
    },
    DefaultPlace {
        name: "Reykjavik",
        zone: "Atlantic/Reykjavik",
        code: "REY",
        region: "Iceland",
        bearing: 250.0,
        scene: "generic",
        latitude: 64.1,
        longitude: -21.9,
    },
    DefaultPlace {
        name: "Dublin",
        zone: "Europe/Dublin",
        code: "DUB",
        region: "Ireland",
        bearing: 295.0,
        scene: "generic",
        latitude: 53.3,
        longitude: -6.3,
    },
    DefaultPlace {
        name: "Paris",
        zone: "Europe/Paris",
        code: "PAR",
        region: "France",
        bearing: 200.0,
        scene: "generic",
        latitude: 48.9,
        longitude: 2.4,
    },
    DefaultPlace {
        name: "Auckland",
        zone: "Pacific/Auckland",
        code: "AKL",
        region: "New Zealand",
        bearing: 160.0,
        scene: "generic",
        latitude: -36.8,
        longitude: 174.8,
    },
    DefaultPlace {
        name: "Honolulu",
        zone: "Pacific/Honolulu",
        code: "HNL",
        region: "United States",
        bearing: 20.0,
        scene: "generic",
        latitude: 21.3,
        longitude: -157.9,
    },
];

/// One saved place with its clock and weather location details.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    /// Stable place id used by the weather cache.
    pub id: String,
    /// Display name.
    pub name: String,
    /// IANA time zone.
    pub zone: String,
    /// Three-letter dial label.
    pub code: String,
    /// Country or region shown under the city name.
    pub region: String,
    /// Bearing from Home in degrees clockwise from north.
    pub bearing: f32,
    /// Skyline scene id such as `london` or `bangkok`, else `generic`.
    pub scene: String,
    /// Latitude in degrees.
    pub latitude: f64,
    /// Longitude in degrees.
    pub longitude: f64,
}

impl Place {
    /// The core world model's city entry for this place.
    pub fn city(&self) -> City {
        City {
            name: self.name.clone(),
            zone: self.zone.clone(),
        }
    }

    /// True when the place has a location to ask a weather provider about.
    pub fn has_coordinates(&self) -> bool {
        self.latitude.is_finite()
            && self.longitude.is_finite()
            && self.latitude.abs() <= 90.0
            && self.longitude.abs() <= 180.0
            && !(self.latitude == 0.0 && self.longitude == 0.0)
    }
}

/// Errors while reading the local places file.
#[derive(Debug)]
pub enum PlaceError {
    /// The file could not be read.
    Io(io::Error),
    /// The file had no complete place lines.
    Empty,
}

impl fmt::Display for PlaceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "{error}"),
            Self::Empty => write!(formatter, "places file has no saved places"),
        }
    }
}

impl std::error::Error for PlaceError {}

impl From<io::Error> for PlaceError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

fn place_id(name: &str, zone: &str) -> String {
    let mut id = String::new();
    for character in name.chars() {
        if character.is_ascii_alphanumeric() {
            id.push(character.to_ascii_lowercase());
        } else if !id.ends_with('-') {
            id.push('-');
        }
    }
    while id.ends_with('-') {
        id.pop();
    }
    if id.is_empty() {
        id.push_str("place");
    }
    if !zone.is_empty() {
        id.push('-');
        for character in zone.chars() {
            if character.is_ascii_alphanumeric() {
                id.push(character.to_ascii_lowercase());
            } else if !id.ends_with('-') {
                id.push('-');
            }
        }
        while id.ends_with('-') {
            id.pop();
        }
    }
    id
}

/// Built-in sample places, before applying a preview city count.
pub fn default_places() -> Vec<Place> {
    DEFAULT_PLACES
        .iter()
        .map(|place| Place {
            id: place_id(place.name, place.zone),
            name: place.name.to_owned(),
            zone: place.zone.to_owned(),
            code: place.code.to_owned(),
            region: place.region.to_owned(),
            bearing: place.bearing,
            scene: place.scene.to_owned(),
            latitude: place.latitude,
            longitude: place.longitude,
        })
        .collect()
}

/// Reads places from a local settings file.
pub fn load_places(path: &Path) -> Result<Vec<Place>, PlaceError> {
    let text = fs::read_to_string(path)?;
    let places = parse_places(&text);
    if places.is_empty() {
        Err(PlaceError::Empty)
    } else {
        Ok(places)
    }
}

/// Parses one place per line; comments and blank lines are ignored.
pub fn parse_places(text: &str) -> Vec<Place> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(parse_line)
        .collect()
}

fn parse_line(line: &str) -> Option<Place> {
    let fields: Vec<&str> = line.split('|').map(str::trim).collect();
    let name = fields.first().copied().unwrap_or_default();
    let zone = fields.get(1).copied().unwrap_or_default();
    if name.is_empty() || zone.is_empty() {
        return None;
    }
    let fallback = fallback_place(name, zone);
    let bearing = fields
        .get(4)
        .and_then(|value| value.parse::<f32>().ok())
        .filter(|value| value.is_finite())
        .map_or(fallback.bearing, |value| value.rem_euclid(360.0));
    let latitude = fields
        .get(6)
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && value.abs() <= 90.0)
        .unwrap_or(fallback.latitude);
    let longitude = fields
        .get(7)
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && value.abs() <= 180.0)
        .unwrap_or(fallback.longitude);
    Some(Place {
        id: place_id(name, zone),
        name: name.to_owned(),
        zone: zone.to_owned(),
        code: field_or(fields.get(2), &fallback.code),
        region: field_or(fields.get(3), &fallback.region),
        bearing,
        scene: normalize_scene(fields.get(5).copied().unwrap_or_default()),
        latitude,
        longitude,
    })
}

fn field_or(value: Option<&&str>, fallback: &str) -> String {
    match value.copied().map(str::trim) {
        Some(text) if !text.is_empty() => text.to_owned(),
        _ => fallback.to_owned(),
    }
}

fn normalize_scene(scene: &str) -> String {
    match scene.trim().to_ascii_lowercase().as_str() {
        "london" => "london".to_owned(),
        "sydney" => "sydney".to_owned(),
        _ => "generic".to_owned(),
    }
}

fn fallback_place(name: &str, zone: &str) -> Place {
    if let Some(default) = DEFAULT_PLACES
        .iter()
        .find(|place| place.name == name && place.zone == zone)
    {
        return Place {
            id: place_id(name, zone),
            name: name.to_owned(),
            zone: zone.to_owned(),
            code: default.code.to_owned(),
            region: default.region.to_owned(),
            bearing: default.bearing,
            scene: default.scene.to_owned(),
            latitude: default.latitude,
            longitude: default.longitude,
        };
    }
    let letters: String = name
        .chars()
        .filter(|character| character.is_alphanumeric())
        .take(3)
        .collect();
    let mut code = letters.to_ascii_uppercase();
    while code.len() < 3 {
        code.push('X');
    }
    let mut scene = "generic";
    if let Some((_, _, label, art)) = CITY_ART
        .iter()
        .find(|(city, city_zone, _, _)| *city == name && *city_zone == zone)
    {
        code = (*label).to_owned();
        scene = art;
    }
    let hash = name.bytes().fold(0_u32, |value, byte| {
        value.wrapping_mul(33).wrapping_add(u32::from(byte))
    });
    Place {
        id: place_id(name, zone),
        name: name.to_owned(),
        zone: zone.to_owned(),
        code,
        region: "Saved place".to_owned(),
        bearing: (hash % 360) as f32,
        scene: scene.to_owned(),
        latitude: 0.0,
        longitude: 0.0,
    }
}

/// Formats places in the local settings file format.
pub fn encode_places(places: &[Place]) -> String {
    let mut text = String::from(SETTINGS_HEADER);
    text.push('\n');
    for place in places {
        text.push_str(&format!(
            "{}|{}|{}|{}|{:.1}|{}|{:.4}|{:.4}\n",
            place.name,
            place.zone,
            place.code,
            place.region,
            place.bearing,
            place.scene,
            place.latitude,
            place.longitude
        ));
    }
    text
}

/// Saves places to a local settings file.
pub fn save_places(path: &Path, places: &[Place]) -> io::Result<()> {
    write_atomic(path, &encode_places(places))
}

/// City that stands for a time zone, for example Kathmandu for `Asia/Kathmandu`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZoneCity {
    /// City name shown on the World page.
    pub name: String,
    /// Three-letter dial label.
    pub code: String,
    /// Art key.
    pub scene: String,
}

/// Names the city of an IANA time zone, with its dial code and art.
pub fn zone_city(zone: &str) -> ZoneCity {
    // Older systems still report the pre-2006 spelling.
    let zone = if zone == "Asia/Katmandu" {
        "Asia/Kathmandu"
    } else {
        zone
    };
    let name = zone.rsplit('/').next().unwrap_or(zone).replace('_', " ");
    let place = fallback_place(&name, zone);
    ZoneCity {
        name: place.name,
        code: place.code,
        scene: place.scene,
    }
}

/// Builds a World clock place from a place saved in app settings.
pub fn from_saved(saved: &glance_core::settings::SavedPlace) -> Place {
    let fallback = fallback_place(&saved.name, &saved.timezone);
    let known = DEFAULT_PLACES
        .iter()
        .find(|place| place.name == saved.name || place_id(place.name, place.zone) == saved.id);
    let code = known.map_or(fallback.code, |place| place.code.to_owned());
    let bearing = known.map_or(fallback.bearing, |place| place.bearing);
    let scene = known.map_or(fallback.scene, |place| place.scene.to_owned());
    Place {
        id: if saved.id.is_empty() {
            place_id(&saved.name, &saved.timezone)
        } else {
            saved.id.clone()
        },
        name: saved.name.clone(),
        zone: if saved.timezone.is_empty() {
            "UTC".to_owned()
        } else {
            saved.timezone.clone()
        },
        code,
        region: if let Some(known) = known {
            known.region.to_owned()
        } else if saved.region.trim().is_empty() {
            fallback.region
        } else {
            saved.region.clone()
        },
        bearing,
        scene,
        latitude: saved.latitude,
        longitude: saved.longitude,
    }
}

/// Builds the Home place used for Home weather from app settings.
pub fn home_place_from_saved(saved: &glance_core::settings::SavedPlace) -> Place {
    let mut place = from_saved(saved);
    place.code = "HOME".to_owned();
    place.bearing = 0.0;
    place.scene = "generic".to_owned();
    place.region = "Local time".to_owned();
    place
}

/// Finds a place by index or returns the configured Home place.
pub fn place_or_home(places: &[Place], home: &Place, selected: Option<usize>) -> Place {
    selected
        .and_then(|index| places.get(index))
        .cloned()
        .unwrap_or_else(|| home.clone())
}

/// Built-in Home place, with sample coordinates for weather.
pub fn home_place() -> Place {
    let meta = crate::sample::home_meta();
    Place {
        id: "home".to_owned(),
        name: "Home".to_owned(),
        zone: crate::sample::HOME_ZONE.to_owned(),
        code: meta.code.to_owned(),
        region: meta.region.to_owned(),
        bearing: meta.bearing,
        scene: "generic".to_owned(),
        latitude: 27.7,
        longitude: 85.3,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn zone_city_names_the_zone_with_its_code_and_art() {
        for (zone, name, code, scene) in [
            ("Asia/Kathmandu", "Kathmandu", "KTM", "generic"),
            ("Asia/Katmandu", "Kathmandu", "KTM", "generic"),
            ("Europe/London", "London", "LON", "london"),
            ("Australia/Sydney", "Sydney", "SYD", "sydney"),
            ("America/New_York", "New York", "NYC", "generic"),
            ("Europe/Copenhagen", "Copenhagen", "CPH", "copenhagen"),
            ("Asia/Hong_Kong", "Hong Kong", "HKG", "hongkong"),
            ("Asia/Bangkok", "Bangkok", "BKK", "bangkok"),
            ("Europe/Madrid", "Madrid", "MAD", "madrid"),
            ("UTC", "UTC", "UTC", "generic"),
        ] {
            let city = zone_city(zone);
            assert_eq!(
                (city.name.as_str(), city.code.as_str(), city.scene.as_str()),
                (name, code, scene)
            );
        }
    }

    #[test]
    fn a_city_gets_its_art_only_in_its_own_time_zone() {
        let fairfax = fallback_place("Fairfax", "America/New_York");
        assert_eq!(
            (fairfax.code.as_str(), fairfax.scene.as_str()),
            ("FFX", "fairfax")
        );
        let other = fallback_place("Fairfax", "America/Los_Angeles");
        assert_eq!(
            (other.code.as_str(), other.scene.as_str()),
            ("FAI", "generic")
        );
        assert_eq!(
            fallback_place("Coral Gables", "America/New_York").scene,
            "coralgables"
        );
    }

    #[test]
    fn defaults_cover_the_sample_cities_scenes_and_coordinates() {
        let places = default_places();
        assert_eq!(places.len(), 12);
        assert_eq!(places[0].name, "London");
        assert_eq!(places[0].scene, "london");
        assert!((places[0].latitude - 51.5).abs() < 1e-6);
        assert_eq!(places[3].name, "Sydney");
        assert_eq!(places[3].scene, "sydney");
        assert!(
            places
                .iter()
                .filter(|place| place.scene == "generic")
                .count()
                >= 10
        );
        assert!(places.iter().all(Place::has_coordinates));
        let home = home_place();
        assert_eq!(home.name, "Home");
        assert_eq!(home.scene, "generic");
        assert!(home.has_coordinates());
    }

    #[test]
    fn places_round_trip_through_the_local_settings_file() {
        let places = default_places();
        let encoded = encode_places(&places[..3]);
        let parsed = parse_places(&encoded);
        assert_eq!(parsed, places[..3]);
    }

    #[test]
    fn short_lines_get_sensible_fallbacks() {
        let parsed = parse_places(
            "# comment\n\nParis|Europe/Paris\nTestville|Etc/UTC|TST|Testland|90|sydney|12.5|-3.2\n",
        );
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].code, "PAR");
        assert_eq!(parsed[0].scene, "generic");
        assert!((parsed[0].latitude - 48.9).abs() < 1e-6);
        assert_eq!(parsed[1].code, "TST");
        assert_eq!(parsed[1].region, "Testland");
        assert_eq!(parsed[1].scene, "sydney");
        assert!((parsed[1].latitude - 12.5).abs() < 1e-6);
        assert!((parsed[1].longitude + 3.2).abs() < 1e-6);
        assert!(parsed[1].has_coordinates());
    }

    #[test]
    fn settings_places_keep_known_metadata_and_ids() {
        let mut settings = glance_core::settings::AppSettings::default();
        // A new install shows only Home; the sample cities are added here explicitly.
        assert!(settings.places.is_empty());
        // Home is blank and follows the phone clock until a place is chosen or located.
        let blank = home_place_from_saved(&settings.effective_home());
        assert_eq!(blank.id, "system-time");
        assert!(blank.name.is_empty());
        assert!(!blank.zone.is_empty());
        assert!(!blank.has_coordinates());
        settings.places = glance_core::settings::default_places();
        settings.home_place = settings.places[0].clone();
        let home = home_place_from_saved(&settings.effective_home());
        assert_eq!(home.code, "HOME");
        assert_eq!(home.scene, "generic");
        assert_eq!(home.id, "kathmandu");
        assert!(home.has_coordinates());
        let saved: Vec<Place> = settings.places.iter().map(from_saved).collect();
        assert_eq!(saved.len(), 6);
        let london = saved.iter().find(|place| place.name == "London").unwrap();
        assert_eq!(london.code, "LON");
        assert_eq!(london.scene, "london");
        assert_eq!(london.bearing, 310.0);
        assert_eq!(london.id, "london");
        let sydney = saved.iter().find(|place| place.name == "Sydney").unwrap();
        assert_eq!(sydney.scene, "sydney");
    }

    #[test]
    fn load_places_reads_and_save_places_writes() {
        let directory = std::env::temp_dir().join(format!(
            "glance-places-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |value| value.as_nanos())
        ));
        let path = directory.join("places.txt");
        let places = default_places();
        save_places(&path, &places[..2]).unwrap();
        let loaded = load_places(&path).unwrap();
        assert_eq!(loaded, places[..2]);
        let _ = fs::remove_dir_all(directory);
    }
}
