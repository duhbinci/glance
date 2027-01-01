//! Durable app settings with numbered schema migrations and atomic writes.

use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;

use crate::Timestamp;
use crate::update::{DEFAULT_MANIFEST_URL, MAX_URL_CHARS};

/// Update settings file name inside the app's private data directory.
pub const SETTINGS_FILE: &str = "update-settings.json";
/// Backup of the last valid update settings file, written before replacing it.
pub const BACKUP_FILE: &str = "update-settings.json.bak";
/// Current settings schema version.
pub const CURRENT_SCHEMA: u32 = 3;
/// Largest settings file read from storage.
pub const MAX_SETTINGS_BYTES: u64 = 64 * 1024;
/// How often automatic update checks may contact the release source.
pub const AUTO_CHECK_INTERVAL_SECONDS: i64 = 24 * 60 * 60;

/// Clock display preferences.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClockSettings {
    /// Use a 12-hour clock with AM/PM.
    pub twelve_hour: bool,
    /// Use Devanagari digits for numbers.
    pub nepali_digits: bool,
}

impl Default for ClockSettings {
    fn default() -> Self {
        Self {
            twelve_hour: true,
            nepali_digits: false,
        }
    }
}

/// Update check preferences.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateSettings {
    /// Check for releases automatically when the app starts.
    pub auto_check: bool,
    /// HTTPS address of the release manifest.
    pub manifest_url: String,
    /// Timestamp of the last successful check.
    pub last_checked: Option<String>,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            auto_check: true,
            manifest_url: DEFAULT_MANIFEST_URL.to_owned(),
            last_checked: None,
        }
    }
}

/// How often the dashboard pages refresh their data on their own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RefreshSettings {
    /// Minutes between automatic refreshes, kept between 1 and 60.
    pub interval_minutes: u32,
}

impl Default for RefreshSettings {
    fn default() -> Self {
        Self {
            interval_minutes: 5,
        }
    }
}

impl RefreshSettings {
    /// Smallest allowed interval.
    pub const MIN_MINUTES: u32 = 1;
    /// Largest allowed interval.
    pub const MAX_MINUTES: u32 = 60;

    /// The interval clamped to the supported range.
    pub fn effective_minutes(&self) -> u32 {
        self.interval_minutes
            .clamp(Self::MIN_MINUTES, Self::MAX_MINUTES)
    }

    /// Choices offered in Settings.
    pub const MINUTES: [u32; 6] = [1, 5, 10, 15, 30, 60];
}

/// Whether Home uses a fixed saved place or the phone's approximate current location.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LocationMode {
    /// Use the saved Home place.
    #[default]
    Fixed,
    /// Use the last approximate current location.
    Current,
}

impl LocationMode {
    /// Label for the settings page.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Fixed => "Fixed place",
            Self::Current => "Current location",
        }
    }
}

/// Sky theme override; Auto follows the clock/weather phase like PhoneBox.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeChoice {
    /// Follow the clock phase.
    #[default]
    Auto,
    /// Day sky.
    Day,
    /// Dawn sky.
    Dawn,
    /// Dusk sky.
    Dusk,
    /// Night sky.
    Night,
}

impl ThemeChoice {
    /// All choices in cycle order.
    pub const ALL: [Self; 5] = [Self::Auto, Self::Day, Self::Dawn, Self::Dusk, Self::Night];

    /// Label for the settings page.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Day => "Day",
            Self::Dawn => "Dawn",
            Self::Dusk => "Dusk",
            Self::Night => "Night",
        }
    }

    /// Next theme when the button is tapped.
    pub const fn next(self) -> Self {
        match self {
            Self::Auto => Self::Day,
            Self::Day => Self::Dawn,
            Self::Dawn => Self::Dusk,
            Self::Dusk => Self::Night,
            Self::Night => Self::Auto,
        }
    }

    /// Fixed phase key, or `None` when Auto follows the clock/weather.
    pub const fn phase(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::Day => Some("day"),
            Self::Dawn => Some("dawn"),
            Self::Dusk => Some("dusk"),
            Self::Night => Some("night"),
        }
    }

    /// Parses a stored theme name.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "auto" => Some(Self::Auto),
            "day" => Some(Self::Day),
            "dawn" => Some(Self::Dawn),
            "dusk" => Some(Self::Dusk),
            "night" => Some(Self::Night),
            _ => None,
        }
    }
}

/// Approximate coordinates from the phone's coarse location provider.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct GeoPoint {
    /// Latitude rounded to one decimal place.
    pub latitude: f64,
    /// Longitude rounded to one decimal place.
    pub longitude: f64,
}

impl GeoPoint {
    /// Creates a point with coordinates rounded to one decimal place (about 11 km).
    pub fn rounded(latitude: f64, longitude: f64) -> Self {
        Self {
            latitude: round_one(latitude),
            longitude: round_one(longitude),
        }
    }

    /// Formats the approximate coordinates for display.
    pub fn detail(self) -> String {
        format!("{:.1}, {:.1}", self.latitude, self.longitude)
    }
}

fn round_one(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// A saved place stored in app settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedPlace {
    /// Stable identifier, such as `kathmandu` or `geo-123`.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Region or country shown under the name.
    #[serde(default)]
    pub region: String,
    /// IANA time zone name.
    #[serde(default)]
    pub timezone: String,
    /// Latitude in degrees.
    pub latitude: f64,
    /// Longitude in degrees.
    pub longitude: f64,
}

impl SavedPlace {
    /// True for the blank placeholder Home that follows the phone's clock.
    pub fn is_system_time(&self) -> bool {
        self.id == SYSTEM_TIME_PLACE_ID
    }

    /// Creates a saved place.
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        region: impl Into<String>,
        timezone: impl Into<String>,
        latitude: f64,
        longitude: f64,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            region: region.into(),
            timezone: timezone.into(),
            latitude,
            longitude,
        }
    }
}

/// Id of the placeholder Home used until a place is chosen or inferred from location.
pub const SYSTEM_TIME_PLACE_ID: &str = "system-time";

/// Default Home on a brand-new install: no city, just the phone's own clock.
///
/// The name stays blank and the zone is resolved from the phone each time it is read
/// (see [`AppSettings::effective_home`]). A first location grant replaces it.
pub fn default_home_place() -> SavedPlace {
    SavedPlace::new(SYSTEM_TIME_PLACE_ID, "", "", "UTC", 0.0, 0.0)
}

/// Kathmandu, kept as a sample city for tests and previews.
fn kathmandu_place() -> SavedPlace {
    SavedPlace::new(
        "kathmandu",
        "Kathmandu",
        "Bagmati, Nepal",
        "Asia/Kathmandu",
        27.7172,
        85.324,
    )
}

/// Default saved places for a brand-new install (all public city centres).
pub fn default_places() -> Vec<SavedPlace> {
    vec![
        kathmandu_place(),
        SavedPlace::new(
            "london",
            "London",
            "England, United Kingdom",
            "Europe/London",
            51.5072,
            -0.1276,
        ),
        SavedPlace::new(
            "new-york",
            "New York",
            "New York, United States",
            "America/New_York",
            40.7128,
            -74.006,
        ),
        SavedPlace::new(
            "tokyo",
            "Tokyo",
            "Tokyo, Japan",
            "Asia/Tokyo",
            35.6762,
            139.6503,
        ),
        SavedPlace::new(
            "sydney",
            "Sydney",
            "New South Wales, Australia",
            "Australia/Sydney",
            -33.8688,
            151.2093,
        ),
        SavedPlace::new(
            "reykjavik",
            "Reykjavik",
            "Capital Region, Iceland",
            "Atlantic/Reykjavik",
            64.1466,
            -21.9426,
        ),
    ]
}

/// A part of the dashboard that reads from, or acts on, one of the paired computers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// The Music page and its buttons.
    Music,
    /// The Shortcuts page.
    Shortcuts,
    /// Claude and Codex usage.
    Usage,
    /// Downloads and the calendar of shows and movies.
    Library,
}

impl Purpose {
    /// Every purpose, in the order Settings lists them.
    pub const ALL: [Self; 4] = [Self::Music, Self::Shortcuts, Self::Usage, Self::Library];

    /// Name in Settings.
    pub fn label(self) -> &'static str {
        match self {
            Self::Music => "Music",
            Self::Shortcuts => "Shortcuts",
            Self::Usage => "AI usage",
            Self::Library => "Library",
        }
    }
}

/// The computer chosen for each purpose, by helper id; empty picks one automatically.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SourceSettings {
    /// For [`Purpose::Music`].
    pub music: String,
    /// For [`Purpose::Shortcuts`].
    pub shortcuts: String,
    /// For [`Purpose::Usage`].
    pub usage: String,
    /// For [`Purpose::Library`].
    pub library: String,
}

impl SourceSettings {
    /// The chosen helper id; empty for automatic.
    pub fn get(&self, purpose: Purpose) -> &str {
        match purpose {
            Purpose::Music => &self.music,
            Purpose::Shortcuts => &self.shortcuts,
            Purpose::Usage => &self.usage,
            Purpose::Library => &self.library,
        }
    }

    /// Chooses a helper by id; empty for automatic.
    pub fn set(&mut self, purpose: Purpose, helper: String) {
        *match purpose {
            Purpose::Music => &mut self.music,
            Purpose::Shortcuts => &mut self.shortcuts,
            Purpose::Usage => &mut self.usage,
            Purpose::Library => &mut self.library,
        } = helper;
    }
}

/// What the dashboard does while nobody touches it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IdleSettings {
    /// Dims the screen to a plain clock in a dark room.
    pub night_clock: bool,
    /// Shows the clock in place of the lock screen.
    pub lock_clock: bool,
    /// Moves on to the next page by itself.
    pub cycle_pages: bool,
    /// Seconds each page stays while cycling.
    pub cycle_seconds: u32,
    /// Page id to stay on instead of cycling; empty for none.
    pub stay_on: String,
    /// Turns to the Music page when another song starts on the computer.
    pub follow_music: bool,
}

impl Default for IdleSettings {
    fn default() -> Self {
        Self {
            night_clock: true,
            lock_clock: true,
            cycle_pages: true,
            cycle_seconds: 15,
            stay_on: String::new(),
            follow_music: true,
        }
    }
}

impl IdleSettings {
    /// Choices offered for [`Self::cycle_seconds`].
    pub const SECONDS: [u32; 6] = [10, 15, 30, 60, 120, 300];

    /// Seconds each page stays, within a sensible range.
    pub fn effective_seconds(&self) -> u32 {
        self.cycle_seconds.clamp(5, 3600)
    }

    /// The page to stay on, unless none is chosen or it is hidden.
    pub fn pinned<'a>(&'a self, pages: &PageSettings) -> Option<&'a str> {
        let id = self.stay_on.as_str();
        (PAGE_IDS.contains(&id) && !pages.is_hidden(id)).then_some(id)
    }
}

/// Dashboard page ids, in swipe order.
pub const PAGE_IDS: [&str; 10] = [
    "home",
    "music",
    "calendar",
    "world",
    "claude",
    "ship",
    "system",
    "library",
    "shortcuts",
    "focus",
];

/// Dashboard page preferences.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PageSettings {
    /// Page ids hidden from the dashboard. Home is never hidden.
    pub hidden: Vec<String>,
    /// Page ids whose background art is turned off.
    pub plain: Vec<String>,
}

impl PageSettings {
    /// True when the page id is hidden. Home is never hidden.
    pub fn is_hidden(&self, id: &str) -> bool {
        id != "home" && self.hidden.iter().any(|hidden| hidden == id)
    }

    /// True when the page id has no background art.
    pub fn is_plain(&self, id: &str) -> bool {
        self.plain.iter().any(|plain| plain == id)
    }

    /// Shows or hides a dashboard page. Home cannot be hidden.
    pub fn toggle_hidden(&mut self, id: &str) {
        if id == "home" || !PAGE_IDS.contains(&id) {
            return;
        }
        toggle_entry(&mut self.hidden, id);
    }

    /// Turns the background art of a dashboard page on or off.
    pub fn toggle_plain(&mut self, id: &str) {
        if !PAGE_IDS.contains(&id) {
            return;
        }
        toggle_entry(&mut self.plain, id);
    }
}

fn toggle_entry(list: &mut Vec<String>, id: &str) {
    if let Some(index) = list.iter().position(|entry| entry == id) {
        list.remove(index);
    } else {
        list.push(id.to_owned());
    }
}

/// All persistent settings owned by the app.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    /// Clock preferences.
    pub clock: ClockSettings,
    /// Update preferences.
    pub updates: UpdateSettings,
    /// Automatic page refresh interval.
    pub refresh: RefreshSettings,
    /// Sky theme override.
    pub theme: ThemeChoice,
    /// Fixed Home place used when `location_mode` is Fixed.
    pub home_place: SavedPlace,
    /// Saved places shown in Settings and available to pages.
    pub places: Vec<SavedPlace>,
    /// Fixed place or approximate current location.
    pub location_mode: LocationMode,
    /// Last coarse location when `location_mode` is Current.
    pub current_location: Option<GeoPoint>,
    /// Dashboard page show/hide and art preferences.
    pub pages: PageSettings,
    /// Night clock and page cycling.
    pub idle: IdleSettings,
    /// Which paired computer serves what.
    pub sources: SourceSettings,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            clock: ClockSettings::default(),
            updates: UpdateSettings::default(),
            refresh: RefreshSettings::default(),
            theme: ThemeChoice::default(),
            home_place: default_home_place(),
            // Only Home is shown by default; the user adds other clocks themselves.
            places: Vec::new(),
            location_mode: LocationMode::Fixed,
            current_location: None,
            pages: PageSettings::default(),
            idle: IdleSettings::default(),
            sources: SourceSettings::default(),
        }
    }
}

impl AppSettings {
    /// The Home place currently in effect, including approximate current location.
    pub fn effective_home(&self) -> SavedPlace {
        match (self.location_mode, self.current_location) {
            (LocationMode::Current, Some(point)) => SavedPlace {
                id: "current-location".to_owned(),
                name: "Current location".to_owned(),
                region: format!("Approx. {}", point.detail()),
                timezone: phone_timezone(),
                latitude: point.latitude,
                longitude: point.longitude,
            },
            _ if self.home_place.is_system_time() => SavedPlace {
                timezone: phone_timezone(),
                ..self.home_place.clone()
            },
            _ => self.home_place.clone(),
        }
    }

    /// True when `places` has a place with this id.
    pub fn has_place(&self, id: &str) -> bool {
        self.places.iter().any(|place| place.id == id)
    }

    /// Applies a user edit to a place list while keeping Home valid.
    pub fn add_place(&mut self, place: SavedPlace) {
        if let Some(existing) = self
            .places
            .iter_mut()
            .find(|existing| existing.id == place.id)
        {
            *existing = place;
        } else {
            self.places.push(place);
        }
    }

    /// Moves a place one position towards the front or back.
    pub fn move_place(&mut self, index: usize, delta: isize) -> bool {
        let len = self.places.len();
        if index >= len {
            return false;
        }
        let target = index as isize + delta;
        if target < 0 || target as usize >= len {
            return false;
        }
        let target = target as usize;
        self.places.swap(index, target);
        true
    }

    /// Deletes a place, moving Home to the first remaining place if needed.
    pub fn delete_place(&mut self, index: usize) -> Option<SavedPlace> {
        if index >= self.places.len() {
            return None;
        }
        let removed = self.places.remove(index);
        if self.home_place.id == removed.id
            && let Some(first) = self.places.first()
        {
            self.home_place = first.clone();
        }
        Some(removed)
    }

    /// Makes the saved place at `index` the fixed Home.
    pub fn set_home_from_place(&mut self, index: usize) -> bool {
        let Some(place) = self.places.get(index).cloned() else {
            return false;
        };
        self.home_place = place;
        self.location_mode = LocationMode::Fixed;
        true
    }
}

impl AppSettings {
    /// The settings to keep on a paired computer. Without the phone's position and without the
    /// address updates come from, which a computer must not be able to change.
    pub fn to_backup(&self) -> Result<Value, SettingsError> {
        let invalid = |error: serde_json::Error| SettingsError::InvalidFormat {
            message: bounded(&error.to_string()),
        };
        let mut value: Value = serde_json::from_slice(&render_settings(self)?).map_err(invalid)?;
        if let Some(object) = value.as_object_mut() {
            object.remove("current_location");
            object.insert(
                "updates".to_owned(),
                json!({ "auto_check": self.updates.auto_check }),
            );
        }
        Ok(value)
    }

    /// These settings with everything a backup holds put back. The phone keeps its own position
    /// and update address whatever the backup says.
    pub fn with_backup(&self, backup: &Value) -> Result<Self, SettingsError> {
        let (mut restored, _) = parse_settings(backup.to_string().as_bytes())?;
        restored.current_location = self.current_location;
        restored.updates.manifest_url = self.updates.manifest_url.clone();
        restored.updates.last_checked = self.updates.last_checked.clone();
        Ok(restored)
    }
}

/// The phone's IANA time zone, used when Home follows the approximate location.
fn phone_timezone() -> String {
    let zone = jiff::tz::TimeZone::system();
    zone.iana_name()
        .or_else(|| zone.primary_iana_name())
        .filter(|name| !name.is_empty())
        .unwrap_or("UTC")
        .to_owned()
}

/// Errors while loading, migrating or saving settings.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum SettingsError {
    /// Settings file exceeds the bounded size.
    #[error("settings file is too large")]
    TooLarge,
    /// Settings file is not valid JSON.
    #[error("settings file is not valid JSON: {message}")]
    InvalidJson {
        /// Truncated parser message.
        message: String,
    },
    /// Settings file has no schema version field.
    #[error("settings file is missing a schema version")]
    MissingSchema,
    /// Schema version is newer than this build understands.
    #[error("unsupported settings schema: {found}")]
    UnsupportedSchema {
        /// Schema found on disk.
        found: u64,
    },
    /// No migration path exists from the stored schema.
    #[error("no settings migration from schema {from}")]
    MissingMigration {
        /// Schema that could not be upgraded.
        from: u32,
    },
    /// Settings file does not match the schema shape.
    #[error("settings file does not match its schema: {message}")]
    InvalidFormat {
        /// Truncated parser message.
        message: String,
    },
    /// A setting has an invalid value.
    #[error("invalid settings value: {message}")]
    InvalidValue {
        /// Human-readable validation reason.
        message: String,
    },
    /// Settings storage could not be read or written.
    #[error("cannot access settings: {message}")]
    Io {
        /// Readable operating system error.
        message: String,
    },
}

fn bounded(text: &str) -> String {
    const LIMIT: usize = 120;
    if text.chars().count() <= LIMIT {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(LIMIT).collect();
    out.push_str("...");
    out
}

fn io_error(error: io::Error) -> SettingsError {
    SettingsError::Io {
        message: error.to_string(),
    }
}

/// Checks whether the automatic update check should run at `now`.
pub fn auto_check_due(last_checked: Option<&str>, now: Timestamp, interval_seconds: i64) -> bool {
    let Some(text) = last_checked else {
        return true;
    };
    match text.parse::<Timestamp>() {
        Ok(previous) => {
            now.as_second().saturating_sub(previous.as_second()).max(0) >= interval_seconds.max(0)
        }
        Err(_) => true,
    }
}

fn default_updates_json() -> Value {
    json!({
        "auto_check": true,
        "manifest_url": DEFAULT_MANIFEST_URL,
        "last_checked": Value::Null,
    })
}

fn migrate_2_to_3(value: &mut Value) -> Result<(), SettingsError> {
    let Some(object) = value.as_object_mut() else {
        return Err(SettingsError::InvalidFormat {
            message: "settings root must be an object".to_owned(),
        });
    };
    object
        .entry("theme")
        .or_insert_with(|| Value::String("auto".to_owned()));
    if !object.contains_key("home_place")
        && let Ok(place) = serde_json::to_value(default_home_place())
    {
        object.insert("home_place".to_owned(), place);
    }
    if !object.contains_key("places") {
        // New installs start with no extra World clock cities; Home alone is shown.
        object.insert("places".to_owned(), Value::Array(Vec::new()));
    }
    object
        .entry("location_mode")
        .or_insert_with(|| Value::String("fixed".to_owned()));
    Ok(())
}

fn migrate_1_to_2(value: &mut Value) -> Result<(), SettingsError> {
    let Some(object) = value.as_object_mut() else {
        return Err(SettingsError::InvalidFormat {
            message: "settings root must be an object".to_owned(),
        });
    };
    if !object.contains_key("clock") {
        object.insert("clock".to_owned(), json!({}));
    }
    object.entry("updates").or_insert_with(default_updates_json);
    Ok(())
}

fn parse_settings(bytes: &[u8]) -> Result<(AppSettings, bool), SettingsError> {
    let mut value: Value =
        serde_json::from_slice(bytes).map_err(|error| SettingsError::InvalidJson {
            message: bounded(&error.to_string()),
        })?;
    let Some(schema_value) = value.get("schema") else {
        return Err(SettingsError::MissingSchema);
    };
    let Some(found) = schema_value.as_u64() else {
        return Err(SettingsError::InvalidFormat {
            message: "schema must be a whole number".to_owned(),
        });
    };
    let found_u32 = u32::try_from(found).map_err(|_| SettingsError::UnsupportedSchema { found })?;
    if found_u32 == 0 {
        return Err(SettingsError::UnsupportedSchema { found });
    }
    let mut schema = found_u32;
    if schema > CURRENT_SCHEMA {
        return Err(SettingsError::UnsupportedSchema {
            found: u64::from(schema),
        });
    }
    let mut migrated = false;
    while schema < CURRENT_SCHEMA {
        match schema {
            1 => migrate_1_to_2(&mut value)?,
            2 => migrate_2_to_3(&mut value)?,
            from => return Err(SettingsError::MissingMigration { from }),
        }
        schema = schema.saturating_add(1);
        migrated = true;
        let Some(object) = value.as_object_mut() else {
            return Err(SettingsError::InvalidFormat {
                message: "settings root must be an object".to_owned(),
            });
        };
        object.insert("schema".to_owned(), Value::from(schema));
    }
    let settings: AppSettings =
        serde_json::from_value(value).map_err(|error| SettingsError::InvalidFormat {
            message: bounded(&error.to_string()),
        })?;
    validate_settings(&settings)?;
    Ok((settings, migrated))
}

fn validate_settings(settings: &AppSettings) -> Result<(), SettingsError> {
    let url = &settings.updates.manifest_url;
    if url.len() > MAX_URL_CHARS {
        return Err(SettingsError::InvalidValue {
            message: "manifest URL is too long".to_owned(),
        });
    }
    if !url.is_empty() {
        if !url.starts_with("https://") {
            return Err(SettingsError::InvalidValue {
                message: "manifest URL must use https".to_owned(),
            });
        }
        if url
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
        {
            return Err(SettingsError::InvalidValue {
                message: "manifest URL contains whitespace or control characters".to_owned(),
            });
        }
    }
    if let Some(last_checked) = &settings.updates.last_checked
        && (last_checked.chars().count() > 64
            || last_checked.chars().any(|character| character.is_control()))
    {
        return Err(SettingsError::InvalidValue {
            message: "last update check timestamp is invalid".to_owned(),
        });
    }
    for place in std::iter::once(&settings.home_place).chain(settings.places.iter()) {
        if !place.latitude.is_finite()
            || !place.longitude.is_finite()
            || !(-90.0..=90.0).contains(&place.latitude)
            || !(-180.0..=180.0).contains(&place.longitude)
        {
            return Err(SettingsError::InvalidValue {
                message: format!("place {} has invalid coordinates", place.name),
            });
        }
        if place.name.chars().count() > 120 || place.id.chars().count() > 120 {
            return Err(SettingsError::InvalidValue {
                message: "place name or id is too long".to_owned(),
            });
        }
    }
    if let Some(point) = settings.current_location
        && (!point.latitude.is_finite()
            || !point.longitude.is_finite()
            || !(-90.0..=90.0).contains(&point.latitude)
            || !(-180.0..=180.0).contains(&point.longitude))
    {
        return Err(SettingsError::InvalidValue {
            message: "current location coordinates are invalid".to_owned(),
        });
    }
    Ok(())
}

fn render_settings(settings: &AppSettings) -> Result<Vec<u8>, SettingsError> {
    #[derive(Serialize)]
    struct Document<'a> {
        schema: u32,
        clock: &'a ClockSettings,
        updates: &'a UpdateSettings,
        theme: ThemeChoice,
        home_place: &'a SavedPlace,
        places: &'a [SavedPlace],
        location_mode: LocationMode,
        current_location: Option<GeoPoint>,
        pages: &'a PageSettings,
        refresh: &'a RefreshSettings,
        idle: &'a IdleSettings,
        sources: &'a SourceSettings,
    }
    let mut bytes = serde_json::to_vec_pretty(&Document {
        schema: CURRENT_SCHEMA,
        clock: &settings.clock,
        updates: &settings.updates,
        theme: settings.theme,
        home_place: &settings.home_place,
        places: &settings.places,
        location_mode: settings.location_mode,
        current_location: settings.current_location,
        pages: &settings.pages,
        refresh: &settings.refresh,
        idle: &settings.idle,
        sources: &settings.sources,
    })
    .map_err(|error| SettingsError::Io {
        message: error.to_string(),
    })?;
    bytes.push(b'\n');
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_SETTINGS_BYTES {
        return Err(SettingsError::TooLarge);
    }
    Ok(bytes)
}

fn read_limited(path: &Path) -> Result<Option<Vec<u8>>, SettingsError> {
    match fs::metadata(path) {
        Ok(metadata) => {
            if metadata.len() > MAX_SETTINGS_BYTES {
                return Err(SettingsError::TooLarge);
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error(error)),
    }
    let file = File::open(path).map_err(io_error)?;
    let mut bytes = Vec::new();
    file.take(MAX_SETTINGS_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_SETTINGS_BYTES {
        return Err(SettingsError::TooLarge);
    }
    Ok(Some(bytes))
}

fn temp_path(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("settings.tmp");
    path.with_file_name(format!("{name}.{}.tmp", std::process::id()))
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), SettingsError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(io_error)?;
    }
    let temp = temp_path(path);
    let write_result = (|| -> Result<(), SettingsError> {
        let mut file = File::create(&temp).map_err(io_error)?;
        file.write_all(bytes).map_err(io_error)?;
        file.sync_all().map_err(io_error)?;
        drop(file);
        fs::rename(&temp, path).map_err(io_error)?;
        Ok(())
    })();
    if write_result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    write_result
}

/// Loads and saves [`AppSettings`] inside one app data directory.
#[derive(Clone, Debug, PartialEq)]
pub struct SettingsStore {
    dir: PathBuf,
    settings: AppSettings,
}

impl SettingsStore {
    /// Opens the settings file under `dir`, creating the directory and migrating old schemas.
    pub fn open(dir: impl AsRef<Path>) -> Result<Self, SettingsError> {
        let dir = dir.as_ref().to_path_buf();
        fs::create_dir_all(&dir).map_err(io_error)?;
        let main_path = dir.join(SETTINGS_FILE);
        let backup_path = dir.join(BACKUP_FILE);
        let Some(original) = read_limited(&main_path)? else {
            return Ok(Self {
                dir,
                settings: AppSettings::default(),
            });
        };
        let (settings, migrated) = parse_settings(&original)?;
        if migrated {
            let rendered = render_settings(&settings)?;
            write_atomic(&backup_path, &original)?;
            if let Err(error) = write_atomic(&main_path, &rendered) {
                let _ = write_atomic(&main_path, &original);
                return Err(error);
            }
        }
        Ok(Self { dir, settings })
    }

    /// Returns the loaded settings.
    pub fn settings(&self) -> &AppSettings {
        &self.settings
    }

    /// Validates and atomically saves settings, keeping a backup of the previous file.
    pub fn save(&mut self, settings: AppSettings) -> Result<(), SettingsError> {
        validate_settings(&settings)?;
        let rendered = render_settings(&settings)?;
        let main_path = self.dir.join(SETTINGS_FILE);
        let backup_path = self.dir.join(BACKUP_FILE);
        if let Some(current) = read_limited(&main_path)? {
            write_atomic(&backup_path, &current)?;
        }
        write_atomic(&main_path, &rendered)?;
        self.settings = settings;
        Ok(())
    }

    /// Replaces settings with defaults and saves them.
    pub fn reset(&mut self) -> Result<(), SettingsError> {
        self.save(AppSettings::default())
    }
}

impl fmt::Display for SettingsStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.dir.display())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "glance-settings-test-{}-{name}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn default_home_is_blank_and_follows_the_phone_clock() {
        let settings = AppSettings::default();
        assert!(settings.places.is_empty());
        assert!(settings.home_place.is_system_time());
        let home = settings.effective_home();
        assert!(home.name.is_empty());
        assert!(!home.timezone.is_empty());
        // A first location grant counts as "no Home chosen yet".
        let mut chosen = settings.clone();
        chosen.home_place = kathmandu_place();
        assert!(!chosen.home_place.is_system_time());
        assert_eq!(chosen.effective_home().name, "Kathmandu");
    }

    #[test]
    fn defaults_and_round_trip_persist() {
        let dir = temp_dir("roundtrip");
        let mut store = SettingsStore::open(&dir).unwrap();
        assert_eq!(store.settings(), &AppSettings::default());
        assert!(store.settings().clock.twelve_hour);
        assert!(store.settings().updates.auto_check);
        assert_eq!(store.settings().updates.manifest_url, DEFAULT_MANIFEST_URL);

        let mut changed = store.settings().clone();
        changed.clock.twelve_hour = false;
        changed.clock.nepali_digits = true;
        changed.updates.auto_check = false;
        changed.updates.manifest_url = "https://updates.example/manifest.json".to_owned();
        changed.updates.last_checked = Some("2026-12-16T12:00:00Z".to_owned());
        changed.refresh.interval_minutes = 17;
        changed.idle.cycle_seconds = 30;
        changed.sources.music = "h0123456789abcdef".to_owned();
        changed.idle.stay_on = "library".to_owned();
        store.save(changed.clone()).unwrap();

        let reopened = SettingsStore::open(&dir).unwrap();
        assert_eq!(reopened.settings(), &changed);
        assert!(dir.join(SETTINGS_FILE).is_file());
        // Saving the first settings value created no backup of a prior file, so the backup
        // appears only after a second save.
        store.save(AppSettings::default()).unwrap();
        assert!(dir.join(BACKUP_FILE).is_file());
        let backup = fs::read_to_string(dir.join(BACKUP_FILE)).unwrap();
        assert!(backup.contains("updates.example"));

        store.reset().unwrap();
        assert_eq!(
            SettingsStore::open(&dir).unwrap().settings(),
            &AppSettings::default()
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn migrates_schema_one_and_keeps_backup() {
        let dir = temp_dir("migrate");
        let old = br#"{"schema":1,"clock":{"twelve_hour":false,"nepali_digits":true}}"#;
        fs::write(dir.join(SETTINGS_FILE), old).unwrap();

        let store = SettingsStore::open(&dir).unwrap();
        assert!(!store.settings().clock.twelve_hour);
        assert!(store.settings().clock.nepali_digits);
        assert!(store.settings().updates.auto_check);
        assert_eq!(store.settings().updates.manifest_url, DEFAULT_MANIFEST_URL);
        assert_eq!(fs::read(dir.join(BACKUP_FILE)).unwrap(), old.to_vec());
        let saved: Value =
            serde_json::from_slice(&fs::read(dir.join(SETTINGS_FILE)).unwrap()).unwrap();
        assert_eq!(saved["schema"], json!(CURRENT_SCHEMA));
        assert_eq!(saved["clock"]["nepali_digits"], json!(true));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn rejects_corrupt_future_and_large_files_without_overwriting() {
        let dir = temp_dir("invalid");
        let main = dir.join(SETTINGS_FILE);

        fs::write(&main, b"{broken").unwrap();
        assert!(matches!(
            SettingsStore::open(&dir).unwrap_err(),
            SettingsError::InvalidJson { .. }
        ));
        assert_eq!(fs::read(&main).unwrap(), b"{broken");

        let future = br#"{"schema":99,"clock":{},"updates":{}}"#;
        fs::write(&main, future).unwrap();
        assert_eq!(
            SettingsStore::open(&dir).unwrap_err(),
            SettingsError::UnsupportedSchema { found: 99 }
        );
        assert_eq!(fs::read(&main).unwrap(), future.to_vec());

        fs::write(
            &main,
            vec![b' '; usize::try_from(MAX_SETTINGS_BYTES + 1).unwrap()],
        )
        .unwrap();
        assert_eq!(
            SettingsStore::open(&dir).unwrap_err(),
            SettingsError::TooLarge
        );

        fs::write(&main, br#"{"schema":2,"clock":{"twelve_hour":true},"updates":{"manifest_url":"http://example.invalid/m.json"}}"#).unwrap();
        assert!(matches!(
            SettingsStore::open(&dir).unwrap_err(),
            SettingsError::InvalidValue { .. }
        ));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn validates_before_writing() {
        let dir = temp_dir("validation");
        let mut store = SettingsStore::open(&dir).unwrap();
        let mut bad = store.settings().clone();
        bad.updates.manifest_url = "http://example.invalid/manifest.json".to_owned();
        assert!(matches!(
            store.save(bad).unwrap_err(),
            SettingsError::InvalidValue { .. }
        ));
        assert!(!dir.join(SETTINGS_FILE).exists());
        assert_eq!(store.settings(), &AppSettings::default());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn current_location_home_uses_the_phone_timezone_not_the_saved_place() {
        let settings = AppSettings {
            home_place: SavedPlace::new("saved", "Saved home", "", "Nowhere/Saved", -15.0, -47.0),
            location_mode: LocationMode::Current,
            current_location: Some(GeoPoint::rounded(51.5, -0.1)),
            ..AppSettings::default()
        };
        let home = settings.effective_home();
        assert_eq!(home.timezone, phone_timezone());
        assert_ne!(home.timezone, "Nowhere/Saved");
        assert_eq!(home.latitude, 51.5);
        assert_eq!(home.longitude, -0.1);
    }

    #[test]
    fn a_hidden_or_unknown_page_is_not_pinned() {
        let mut pages = PageSettings::default();
        pages.toggle_hidden("music");
        let mut idle = IdleSettings::default();
        assert_eq!(idle.pinned(&pages), None);
        for (id, pinned) in [("calendar", Some("calendar")), ("music", None), ("x", None)] {
            idle.stay_on = id.to_owned();
            assert_eq!(idle.pinned(&pages), pinned);
        }
        idle.cycle_seconds = 0;
        assert_eq!(idle.effective_seconds(), 5);
    }

    #[test]
    fn each_purpose_keeps_its_own_computer() {
        let mut sources = SourceSettings::default();
        sources.set(Purpose::Music, "a".to_owned());
        assert_eq!(sources.get(Purpose::Music), "a");
        assert_eq!(sources.get(Purpose::Library), "");
        sources.set(Purpose::Music, String::new());
        assert_eq!(sources, SourceSettings::default());
    }

    #[test]
    fn refresh_interval_is_clamped() {
        let mut refresh = RefreshSettings {
            interval_minutes: 0,
        };
        assert_eq!(refresh.effective_minutes(), RefreshSettings::MIN_MINUTES);
        refresh.interval_minutes = 999;
        assert_eq!(refresh.effective_minutes(), RefreshSettings::MAX_MINUTES);
        let parsed: AppSettings =
            serde_json::from_str(r#"{"schema":3,"clock":{},"updates":{}}"#).unwrap();
        assert_eq!(parsed.refresh, RefreshSettings::default());
    }

    #[test]
    fn auto_check_due_after_interval_or_missing_time() {
        let now: Timestamp = "2026-12-16T12:00:00Z".parse().unwrap();
        assert!(auto_check_due(None, now, AUTO_CHECK_INTERVAL_SECONDS));
        assert!(auto_check_due(
            Some("not a time"),
            now,
            AUTO_CHECK_INTERVAL_SECONDS
        ));
        assert!(auto_check_due(
            Some("2026-12-15T11:59:59Z"),
            now,
            AUTO_CHECK_INTERVAL_SECONDS
        ));
        assert!(!auto_check_due(
            Some("2026-12-15T12:00:01Z"),
            now,
            AUTO_CHECK_INTERVAL_SECONDS
        ));
    }

    #[test]
    fn page_settings_toggle_and_round_trip() {
        let mut pages = PageSettings::default();
        assert!(!pages.is_hidden("world"));
        assert!(!pages.is_plain("world"));
        pages.toggle_hidden("world");
        assert!(pages.is_hidden("world"));
        pages.toggle_hidden("world");
        assert!(!pages.is_hidden("world"));
        pages.toggle_hidden("home");
        assert!(!pages.is_hidden("home"), "home cannot be hidden");
        pages.toggle_hidden("nope");
        assert!(pages.hidden.is_empty());
        pages.toggle_plain("ship");
        assert!(pages.is_plain("ship"));
        pages.toggle_plain("ship");
        assert!(!pages.is_plain("ship"));
        pages.toggle_plain("nope");
        assert!(pages.plain.is_empty());

        let dir = temp_dir("pages");
        let mut store = SettingsStore::open(&dir).unwrap();
        let mut settings = store.settings().clone();
        settings.pages.toggle_hidden("ship");
        settings.pages.toggle_plain("calendar");
        store.save(settings.clone()).unwrap();
        assert_eq!(SettingsStore::open(&dir).unwrap().settings(), &settings);
        let _ = fs::remove_dir_all(dir);

        // A file from before the pages field keeps the defaults.
        let dir = temp_dir("pages-old");
        fs::write(
            dir.join(SETTINGS_FILE),
            br#"{"schema":3,"clock":{},"updates":{}}"#,
        )
        .unwrap();
        let store = SettingsStore::open(&dir).unwrap();
        assert_eq!(store.settings().pages, PageSettings::default());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn backup_restores_choices_but_not_position_or_update_address() {
        let mut old = AppSettings::default();
        old.clock.nepali_digits = true;
        old.theme = ThemeChoice::Dusk;
        old.places = default_places();
        old.location_mode = LocationMode::Current;
        old.pages.toggle_hidden("music");
        old.sources.music = "h1".to_owned();
        old.updates.auto_check = false;
        old.updates.manifest_url = "https://old.example/manifest.json".to_owned();
        old.current_location = Some(GeoPoint::rounded(27.7, 85.3));
        let mut backup = old.to_backup().unwrap();
        let text = backup.to_string();
        assert!(!text.contains("old.example") && !text.contains("current_location"));

        // Even a changed backup cannot move the update address.
        backup["updates"]["manifest_url"] = json!("https://evil.example/manifest.json");
        let fresh = AppSettings::default();
        let restored = fresh.with_backup(&backup).unwrap();
        assert_eq!(restored.updates.manifest_url, DEFAULT_MANIFEST_URL);
        assert_eq!(restored.current_location, None);
        assert_eq!(restored.to_backup().unwrap(), old.to_backup().unwrap());

        assert!(fresh.with_backup(&json!({"theme": "dusk"})).is_err());
        assert!(fresh.with_backup(&json!({"schema": 99})).is_err());
    }
}
