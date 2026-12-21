//! Weather, place search and cached forecasts for Glance.
//!
//! Open-Meteo is the primary source; wttr.in is the fallback. Place search uses
//! the Open-Meteo geocoding endpoint. Network calls are synchronous so the app
//! can run them on its own background thread.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Weather older than this is shown as old, never as live.
pub const WEATHER_TTL_SECONDS: i64 = 30 * 60;

/// Network request timeout.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);

/// A saved place: display name, region, IANA zone and coordinates.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    /// Stable identifier, such as `home` or `geo-123`.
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

impl Place {
    /// Creates a place with the usual fields.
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

    /// Rounds coordinates to one decimal place (about 11 km) before any request.
    pub fn rounded_coordinates(&self) -> (f64, f64) {
        (
            round_one_decimal(self.latitude),
            round_one_decimal(self.longitude),
        )
    }

    /// A copy with coordinates rounded to one decimal place.
    pub fn rounded(&self) -> Self {
        let (latitude, longitude) = self.rounded_coordinates();
        Self {
            latitude,
            longitude,
            ..self.clone()
        }
    }
}

fn round_one_decimal(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// One forecast hour's rain outlook.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Hourly {
    /// Local time, such as `14:00`.
    #[serde(default)]
    pub time: String,
    /// Chance of precipitation in percent.
    #[serde(default)]
    pub precipitation_probability: Option<f64>,
    /// Precipitation amount in millimetres.
    #[serde(default)]
    pub precipitation_mm: Option<f64>,
}

/// Current conditions and today's range, keyed by the same mood names as PhoneBox.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Weather {
    /// Current temperature in Celsius.
    pub temperature_c: f64,
    /// Today's high in Celsius, when known.
    #[serde(default)]
    pub high_c: Option<f64>,
    /// Today's low in Celsius, when known.
    #[serde(default)]
    pub low_c: Option<f64>,
    /// Mood key: clear, partly, overcast, haze, fog, drizzle, rain, snow or storm.
    pub mood: String,
    /// Current WMO weather code, when the provider supplied one.
    #[serde(default)]
    pub weather_code: Option<u32>,
    /// True during local daytime.
    #[serde(default)]
    pub is_day: bool,
    /// Local time of the observation, such as `14:15`.
    #[serde(default)]
    pub current_time: Option<String>,
    /// Current precipitation in millimetres.
    #[serde(default)]
    pub precipitation_mm: f64,
    /// Chance of rain right now, when known.
    #[serde(default)]
    pub precipitation_probability: Option<f64>,
    /// Local sunrise time, such as `06:45`.
    #[serde(default)]
    pub sunrise: Option<String>,
    /// Local sunset time, such as `17:12`.
    #[serde(default)]
    pub sunset: Option<String>,
    /// Next hours' rain outlook.
    #[serde(default)]
    pub hourly: Vec<Hourly>,
}

impl Weather {
    /// Readable condition text for the mood.
    pub fn condition(&self) -> &'static str {
        condition_for_mood(&self.mood)
    }

    /// Rounded current temperature.
    pub fn temperature_rounded(&self) -> i32 {
        self.temperature_c.round() as i32
    }

    /// Rounded high temperature.
    pub fn high_rounded(&self) -> Option<i32> {
        self.high_c.map(|value| value.round() as i32)
    }

    /// Rounded low temperature.
    pub fn low_rounded(&self) -> Option<i32> {
        self.low_c.map(|value| value.round() as i32)
    }

    /// Time-of-day phase from the provider's local observation time and sun times.
    ///
    /// Returns `None` when the provider did not supply enough time information.
    pub fn phase(&self) -> Option<&'static str> {
        if let (Some(now), Some(rise), Some(set)) = (
            self.current_time.as_deref().and_then(minutes_of_day),
            self.sunrise.as_deref().and_then(minutes_of_day),
            self.sunset.as_deref().and_then(minutes_of_day),
        ) && rise < set
        {
            return Some(if now < rise || now >= set {
                "night"
            } else if now < rise + 75 {
                "dawn"
            } else if now >= set - 75 {
                "dusk"
            } else {
                "day"
            });
        }
        if let Some(now) = self.current_time.as_deref().and_then(minutes_of_day) {
            return Some(match now {
                300..=419 => "dawn",
                420..=1019 => "day",
                1020..=1139 => "dusk",
                _ => "night",
            });
        }
        None
    }
}

fn minutes_of_day(text: &str) -> Option<i32> {
    let (hours, minutes) = text.trim().split_once(':')?;
    let hours = hours.parse::<i32>().ok()?;
    let minutes = minutes
        .chars()
        .take(2)
        .collect::<String>()
        .parse::<i32>()
        .ok()?;
    if (0..24).contains(&hours) && (0..60).contains(&minutes) {
        Some(hours * 60 + minutes)
    } else {
        None
    }
}

/// Result of a live fetch, including which provider answered.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FetchedWeather {
    /// `open-meteo` or `wttr.in`.
    pub source: String,
    /// Parsed conditions.
    pub weather: Weather,
}

/// A forecast saved so the app can start with content and mark it old offline.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CachedWeather {
    /// Place identifier the forecast belongs to.
    pub place_id: String,
    /// Latitude the forecast was requested for.
    pub latitude: f64,
    /// Longitude the forecast was requested for.
    pub longitude: f64,
    /// Unix timestamp in seconds when the forecast was fetched.
    pub fetched_at: i64,
    /// Provider that supplied the forecast.
    pub source: String,
    /// Saved conditions.
    pub weather: Weather,
}

impl CachedWeather {
    /// Builds a cache entry stamped with the given fetch time.
    pub fn new(
        place: &Place,
        source: impl Into<String>,
        weather: Weather,
        fetched_at: i64,
    ) -> Self {
        Self {
            place_id: place.id.clone(),
            latitude: place.latitude,
            longitude: place.longitude,
            fetched_at,
            source: source.into(),
            weather,
        }
    }

    /// Age in seconds, clamped at zero for clock changes.
    pub fn age_seconds(&self, now: i64) -> i64 {
        now.saturating_sub(self.fetched_at).max(0)
    }

    /// True when the forecast is within its lifetime.
    pub fn is_fresh(&self, now: i64) -> bool {
        self.age_seconds(now) < WEATHER_TTL_SECONDS
    }

    /// True when the forecast is outside its lifetime.
    pub fn is_stale(&self, now: i64) -> bool {
        !self.is_fresh(now)
    }

    /// True when the saved forecast belongs to this place.
    pub fn matches(&self, place: &Place) -> bool {
        self.place_id == place.id
            || ((self.latitude - place.latitude).abs() < 0.15
                && (self.longitude - place.longitude).abs() < 0.15)
    }
}

/// Errors while fetching or parsing weather and places.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum WeatherError {
    /// The HTTP request failed.
    #[error("weather request failed: {message}")]
    Request { message: String },
    /// The response did not look like the expected JSON.
    #[error("invalid weather response: {message}")]
    Parse { message: String },
    /// Both weather providers failed.
    #[error("weather is unavailable: {open_meteo}; fallback failed: {fallback}")]
    Unavailable {
        open_meteo: String,
        fallback: String,
    },
}

/// Current Unix time in seconds.
pub fn now_unix_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            i64::try_from(duration.as_secs()).unwrap_or(i64::MAX)
        })
}

/// Maps a WMO weather code to a PhoneBox mood key.
pub fn mood_for_wmo(code: u32) -> &'static str {
    match code {
        0 => "clear",
        1 | 2 => "partly",
        3 => "overcast",
        45 | 48 => "fog",
        51 | 53 | 55 | 56 | 57 => "drizzle",
        61 | 63 | 65 | 66 | 67 | 80 | 81 | 82 => "rain",
        71 | 73 | 75 | 77 | 85 | 86 => "snow",
        95 | 96 | 99 => "storm",
        _ => "partly",
    }
}

/// Readable condition for a mood key.
pub fn condition_for_mood(mood: &str) -> &'static str {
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

/// Builds the Open-Meteo forecast URL with rounded coordinates.
pub fn open_meteo_url(place: &Place) -> String {
    let (latitude, longitude) = place.rounded_coordinates();
    format!(
        "https://api.open-meteo.com/v1/forecast?latitude={latitude:.2}&longitude={longitude:.2}\
&current=temperature_2m,is_day,precipitation,weather_code\
&daily=weather_code,temperature_2m_max,temperature_2m_min,sunrise,sunset\
&hourly=precipitation_probability,precipitation\
&forecast_days=1&timezone=auto"
    )
}

/// Builds the wttr.in JSON fallback URL with rounded coordinates.
pub fn wttr_url(place: &Place) -> String {
    let (latitude, longitude) = place.rounded_coordinates();
    format!("https://wttr.in/{latitude:.2},{longitude:.2}?format=j1")
}

/// Builds the Open-Meteo geocoding URL.
pub fn geocoding_url(query: &str) -> String {
    let encoded = utf8_percent_encode(query.trim(), NON_ALPHANUMERIC).to_string();
    format!(
        "https://geocoding-api.open-meteo.com/v1/search?name={encoded}&count=5&language=en&format=json"
    )
}

fn http_agent() -> ureq::Agent {
    let provider = Arc::new(ring_provider());
    let tls = ureq::tls::TlsConfig::builder()
        .unversioned_rustls_crypto_provider(provider)
        .build();
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(REQUEST_TIMEOUT))
        .tls_config(tls)
        .ip_family(ip_family())
        .build();
    config.into()
}

/// On Android, dual-stack Wi-Fi networks can reject the IPv6 route for hosts with AAAA
/// records (geocoding-api.open-meteo.com) with `EACCES` instead of falling through; the
/// weather endpoints always answer over IPv4, so pin the family there.
fn ip_family() -> ureq::config::IpFamily {
    if cfg!(target_os = "android") {
        ureq::config::IpFamily::Ipv4Only
    } else {
        ureq::config::IpFamily::Any
    }
}

#[allow(deprecated)]
fn ring_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

fn get_body(url: &str) -> Result<String, WeatherError> {
    let mut response = http_agent()
        .get(url)
        .call()
        .map_err(|error| WeatherError::Request {
            message: error.to_string(),
        })?;
    response
        .body_mut()
        .read_to_string()
        .map_err(|error| WeatherError::Request {
            message: error.to_string(),
        })
}

/// Fetches current conditions and today's range, trying Open-Meteo then wttr.in.
pub fn fetch_weather(place: &Place) -> Result<FetchedWeather, WeatherError> {
    let place = place.rounded();
    let open_meteo = fetch_open_meteo(&place);
    match open_meteo {
        Ok(weather) => Ok(FetchedWeather {
            source: "open-meteo".to_owned(),
            weather,
        }),
        Err(primary_error) => match fetch_wttr(&place) {
            Ok(weather) => Ok(FetchedWeather {
                source: "wttr.in".to_owned(),
                weather,
            }),
            Err(fallback_error) => Err(WeatherError::Unavailable {
                open_meteo: primary_error.to_string(),
                fallback: fallback_error.to_string(),
            }),
        },
    }
}

/// Fetches and parses an Open-Meteo forecast.
pub fn fetch_open_meteo(place: &Place) -> Result<Weather, WeatherError> {
    let body = get_body(&open_meteo_url(place))?;
    parse_open_meteo(&body)
}

/// Fetches and parses a wttr.in forecast.
pub fn fetch_wttr(place: &Place) -> Result<Weather, WeatherError> {
    let body = get_body(&wttr_url(place))?;
    parse_wttr(&body)
}

/// Searches places by name using Open-Meteo geocoding.
pub fn search_places(query: &str) -> Result<Vec<Place>, WeatherError> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let body = get_body(&geocoding_url(query))?;
    parse_geocoding(&body)
}

#[derive(Deserialize)]
struct OpenMeteoResponse {
    #[serde(default)]
    current: Option<OpenMeteoCurrent>,
    #[serde(default)]
    daily: Option<OpenMeteoDaily>,
    #[serde(default)]
    hourly: Option<OpenMeteoHourly>,
}

#[derive(Deserialize)]
struct OpenMeteoCurrent {
    #[serde(default)]
    time: Option<String>,
    #[serde(default)]
    temperature_2m: Option<f64>,
    #[serde(default)]
    is_day: Option<u8>,
    #[serde(default)]
    precipitation: Option<f64>,
    #[serde(default)]
    weather_code: Option<u32>,
}

#[derive(Deserialize)]
struct OpenMeteoDaily {
    #[serde(default)]
    weather_code: Vec<Option<u32>>,
    #[serde(default)]
    temperature_2m_max: Vec<Option<f64>>,
    #[serde(default)]
    temperature_2m_min: Vec<Option<f64>>,
    #[serde(default)]
    sunrise: Vec<Option<String>>,
    #[serde(default)]
    sunset: Vec<Option<String>>,
}

#[derive(Deserialize)]
struct OpenMeteoHourly {
    #[serde(default)]
    time: Vec<Option<String>>,
    #[serde(default)]
    precipitation_probability: Vec<Option<f64>>,
    #[serde(default)]
    precipitation: Vec<Option<f64>>,
}

/// Parses an Open-Meteo forecast JSON document.
pub fn parse_open_meteo(body: &str) -> Result<Weather, WeatherError> {
    let value: serde_json::Value =
        serde_json::from_str(body).map_err(|error| WeatherError::Parse {
            message: error.to_string(),
        })?;
    // Open-Meteo reports errors as a small JSON object with `error` instead of a forecast.
    if let Some(message) = value.get("error").and_then(|value| value.as_str()) {
        return Err(WeatherError::Parse {
            message: message.to_owned(),
        });
    }
    let response: OpenMeteoResponse =
        serde_json::from_value(value).map_err(|error| WeatherError::Parse {
            message: error.to_string(),
        })?;
    let current = response.current.ok_or_else(|| WeatherError::Parse {
        message: "missing current weather".to_owned(),
    })?;
    let temperature = current.temperature_2m.ok_or_else(|| WeatherError::Parse {
        message: "missing temperature".to_owned(),
    })?;
    let current_code = current.weather_code;
    let daily = response.daily;
    let first = |values: &[Option<f64>]| values.first().copied().flatten();
    let high = daily
        .as_ref()
        .and_then(|daily| first(&daily.temperature_2m_max));
    let low = daily
        .as_ref()
        .and_then(|daily| first(&daily.temperature_2m_min));
    let daily_code = daily
        .as_ref()
        .and_then(|daily| daily.weather_code.first().copied().flatten());
    let code = current_code.or(daily_code);
    let current_time = current.time.as_deref().map(trim_time);
    let sunrise = daily
        .as_ref()
        .and_then(|daily| daily.sunrise.first().cloned().flatten())
        .map(|value| trim_time(&value));
    let sunset = daily
        .as_ref()
        .and_then(|daily| daily.sunset.first().cloned().flatten())
        .map(|value| trim_time(&value));
    let mut hourly = Vec::new();
    if let Some(hourly_data) = response.hourly {
        for (index, time) in hourly_data.time.iter().enumerate() {
            if let Some(time) = time {
                hourly.push(Hourly {
                    time: trim_time(time),
                    precipitation_probability: hourly_data
                        .precipitation_probability
                        .get(index)
                        .copied()
                        .flatten(),
                    precipitation_mm: hourly_data.precipitation.get(index).copied().flatten(),
                });
            }
        }
    }
    let precipitation_probability = current_hour_outlook(&hourly, current_time.as_deref());
    Ok(Weather {
        temperature_c: temperature,
        high_c: high,
        low_c: low,
        mood: code.map_or("partly", mood_for_wmo).to_owned(),
        weather_code: code,
        is_day: current.is_day.unwrap_or(1) != 0,
        current_time,
        precipitation_mm: current.precipitation.unwrap_or(0.0),
        precipitation_probability,
        sunrise,
        sunset,
        hourly,
    })
}

/// Picks the outlook for the observation's local hour instead of assuming midnight.
fn current_hour_outlook(hourly: &[Hourly], current_time: Option<&str>) -> Option<f64> {
    let hour = current_time?.chars().take(2).collect::<String>();
    hourly
        .iter()
        .find(|entry| entry.time.starts_with(&hour) && entry.time.as_bytes().get(2) == Some(&b':'))
        .and_then(|entry| entry.precipitation_probability)
}

fn trim_time(value: &str) -> String {
    match value.split_once('T') {
        Some((_, time)) => time.chars().take(5).collect(),
        None => value.to_owned(),
    }
}

#[derive(Deserialize)]
#[allow(non_snake_case)]
struct WttrResponse {
    #[serde(default)]
    current_condition: Vec<WttrCurrent>,
    #[serde(default)]
    weather: Vec<WttrWeatherDay>,
}

#[derive(Deserialize)]
#[allow(non_snake_case)]
struct WttrCurrent {
    #[serde(default)]
    temp_C: Option<String>,
    #[serde(default)]
    weatherCode: Option<String>,
    #[serde(default)]
    weatherDesc: Vec<WttrValue>,
    #[serde(default)]
    precipMM: Option<String>,
}

#[derive(Deserialize)]
#[allow(non_snake_case)]
struct WttrValue {
    #[serde(default)]
    value: Option<String>,
}

#[derive(Deserialize)]
#[allow(non_snake_case)]
struct WttrWeatherDay {
    #[serde(default)]
    maxtempC: Option<String>,
    #[serde(default)]
    mintempC: Option<String>,
    #[serde(default)]
    hourly: Vec<WttrHour>,
}

#[derive(Deserialize)]
#[allow(non_snake_case)]
struct WttrHour {
    #[serde(default)]
    time: Option<String>,
    #[serde(default)]
    chanceofrain: Option<String>,
    #[serde(default)]
    precipMM: Option<String>,
}

/// Parses a wttr.in `format=j1` document.
pub fn parse_wttr(body: &str) -> Result<Weather, WeatherError> {
    let response: WttrResponse =
        serde_json::from_str(body).map_err(|error| WeatherError::Parse {
            message: error.to_string(),
        })?;
    let current = response
        .current_condition
        .first()
        .ok_or_else(|| WeatherError::Parse {
            message: "missing current condition".to_owned(),
        })?;
    let temperature =
        parse_number(current.temp_C.as_deref()).ok_or_else(|| WeatherError::Parse {
            message: "missing temperature".to_owned(),
        })?;
    let code = parse_u32(current.weatherCode.as_deref());
    let description = current
        .weatherDesc
        .first()
        .and_then(|value| value.value.as_deref())
        .unwrap_or("");
    let mood = mood_for_text(code, description);
    let day = response.weather.first();
    let hourly: Vec<Hourly> = day
        .map(|day| {
            day.hourly
                .iter()
                .filter_map(|hour| {
                    Some(Hourly {
                        time: format_hour(hour.time.as_deref()?),
                        precipitation_probability: parse_number(hour.chanceofrain.as_deref()),
                        precipitation_mm: parse_number(hour.precipMM.as_deref()),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let current_hour = format!("{:02}", local_hour());
    let precipitation_probability = hourly
        .iter()
        .find(|hour| hour.time.starts_with(&current_hour))
        .and_then(|hour| hour.precipitation_probability)
        .or_else(|| {
            hourly
                .first()
                .and_then(|hour| hour.precipitation_probability)
        });
    Ok(Weather {
        temperature_c: temperature,
        high_c: day.and_then(|day| parse_number(day.maxtempC.as_deref())),
        low_c: day.and_then(|day| parse_number(day.mintempC.as_deref())),
        mood: mood.to_owned(),
        weather_code: code,
        is_day: true,
        current_time: None,
        precipitation_mm: parse_number(current.precipMM.as_deref()).unwrap_or(0.0),
        precipitation_probability,
        sunrise: None,
        sunset: None,
        hourly,
    })
}

fn local_hour() -> i32 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(12, |duration| {
            i32::try_from((duration.as_secs() / 3600) % 24).unwrap_or(12)
        })
}

fn format_hour(raw: &str) -> String {
    // wttr.in sends the hour as HHMM without leading zeros, such as "0", "600" or "2130".
    match raw.trim().parse::<u32>().ok() {
        Some(value) if value <= 2359 => {
            let hour = value / 100;
            let minute = value % 100;
            if hour < 24 && minute < 60 {
                format!("{hour:02}:{minute:02}")
            } else {
                String::new()
            }
        }
        _ => String::new(),
    }
}

fn parse_number(raw: Option<&str>) -> Option<f64> {
    raw?.trim().parse::<f64>().ok()
}

fn parse_u32(raw: Option<&str>) -> Option<u32> {
    raw?.trim().parse::<u32>().ok()
}

/// Maps a wttr.in weather code and description to a mood key.
pub fn mood_for_text(code: Option<u32>, description: &str) -> &'static str {
    if let Some(code) = code {
        let mood = match code {
            113 => Some("clear"),
            116 => Some("partly"),
            119 | 122 => Some("overcast"),
            143 | 248 | 260 => Some("fog"),
            179 | 227 | 230 | 317 | 320 | 325 | 326 | 329 | 332 | 335 | 338 | 362 | 365 | 368
            | 371 | 374 | 377 | 392 | 395 => Some("snow"),
            200 | 386 | 389 => Some("storm"),
            176 | 263 | 266 | 281 | 284 | 293 | 296 | 299 | 302 | 305 | 308 | 311 | 314 | 350
            | 353 | 356 | 359 => Some("rain"),
            _ => None,
        };
        if let Some(mood) = mood {
            return mood;
        }
    }
    let text = description.to_ascii_lowercase();
    if text.contains("thunder") || text.contains("storm") {
        "storm"
    } else if text.contains("snow") || text.contains("sleet") || text.contains("ice") {
        "snow"
    } else if text.contains("drizzle") {
        "drizzle"
    } else if text.contains("rain") || text.contains("shower") {
        "rain"
    } else if text.contains("fog") || text.contains("mist") {
        "fog"
    } else if text.contains("haze") || text.contains("smoke") {
        "haze"
    } else if text.contains("overcast") || text.contains("cloud") {
        "overcast"
    } else if text.contains("sunny") || text.contains("clear") {
        "clear"
    } else {
        "partly"
    }
}

#[derive(Deserialize)]
struct GeocodingResponse {
    #[serde(default)]
    results: Vec<GeocodingResult>,
}

#[derive(Deserialize)]
struct GeocodingResult {
    name: String,
    latitude: f64,
    longitude: f64,
    #[serde(default)]
    country: Option<String>,
    #[serde(default)]
    admin1: Option<String>,
    #[serde(default)]
    timezone: Option<String>,
    #[serde(default)]
    id: Option<i64>,
}

/// Parses an Open-Meteo geocoding response into saved places.
pub fn parse_geocoding(body: &str) -> Result<Vec<Place>, WeatherError> {
    let response: GeocodingResponse =
        serde_json::from_str(body).map_err(|error| WeatherError::Parse {
            message: error.to_string(),
        })?;
    Ok(response
        .results
        .into_iter()
        .map(|result| {
            let latitude = round_one_decimal(result.latitude);
            let longitude = round_one_decimal(result.longitude);
            let region = [result.admin1, result.country]
                .into_iter()
                .flatten()
                .filter(|part| !part.trim().is_empty())
                .collect::<Vec<_>>()
                .join(", ");
            let id = match result.id {
                Some(id) => format!("geo-{id}"),
                None => format!("place-{latitude:.1}-{longitude:.1}"),
            };
            Place {
                id,
                name: result.name,
                region,
                timezone: result.timezone.unwrap_or_else(|| "UTC".to_owned()),
                latitude,
                longitude,
            }
        })
        .collect())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn place() -> Place {
        Place::new(
            "home",
            "Kathmandu",
            "Nepal",
            "Asia/Kathmandu",
            27.7172,
            85.324,
        )
    }

    #[test]
    fn coordinates_are_rounded_before_requests() {
        let place = place().rounded();
        assert_eq!(place.latitude, 27.7);
        assert_eq!(place.longitude, 85.3);
        let url = open_meteo_url(&place);
        assert!(url.contains("latitude=27.70&longitude=85.30"));
        let fallback = wttr_url(&place);
        assert!(fallback.contains("wttr.in/27.70,85.30?format=j1"));
    }

    #[test]
    fn geocoding_url_encodes_spaces() {
        let url = geocoding_url("New York");
        assert!(url.contains("name=New%20York"), "{url}");
    }

    #[test]
    fn parses_open_meteo_forecast() {
        let body = r#"{
            "current": {"temperature_2m": 18.4, "is_day": 1, "precipitation": 0.2, "weather_code": 3},
            "daily": {
                "weather_code": [3],
                "temperature_2m_max": [21.2],
                "temperature_2m_min": [9.1],
                "sunrise": ["2026-12-16T06:45"],
                "sunset": ["2026-12-16T17:12"]
            },
            "hourly": {
                "time": ["2026-12-16T14:00", "2026-12-16T15:00"],
                "precipitation_probability": [40, 55],
                "precipitation": [0.1, 0.4]
            }
        }"#;
        let weather = parse_open_meteo(body).unwrap();
        assert_eq!(weather.temperature_rounded(), 18);
        assert_eq!(weather.high_rounded(), Some(21));
        assert_eq!(weather.low_rounded(), Some(9));
        assert_eq!(weather.mood, "overcast");
        assert_eq!(weather.sunrise.as_deref(), Some("06:45"));
        assert_eq!(weather.sunset.as_deref(), Some("17:12"));
        assert_eq!(weather.hourly.len(), 2);
        assert_eq!(weather.hourly[1].precipitation_probability, Some(55.0));
        assert_eq!(weather.condition(), "Overcast");
    }

    #[test]
    fn parses_wttr_fallback() {
        let body = r#"{
            "current_condition": [{
                "temp_C": "17",
                "weatherCode": "116",
                "weatherDesc": [{"value": "Partly cloudy"}],
                "precipMM": "0.0"
            }],
            "weather": [{
                "maxtempC": "20",
                "mintempC": "8",
                "hourly": [
                    {"time": "0", "chanceofrain": "10", "precipMM": "0.0"},
                    {"time": "600", "chanceofrain": "30", "precipMM": "0.2"}
                ]
            }]
        }"#;
        let weather = parse_wttr(body).unwrap();
        assert_eq!(weather.temperature_rounded(), 17);
        assert_eq!(weather.high_rounded(), Some(20));
        assert_eq!(weather.low_rounded(), Some(8));
        assert_eq!(weather.mood, "partly");
        assert_eq!(weather.hourly.len(), 2);
        assert_eq!(weather.hourly[0].time, "00:00");
    }

    #[test]
    fn parses_geocoding_results() {
        let body = r#"{"results": [
            {"id": 1283240, "name": "Kathmandu", "latitude": 27.70169, "longitude": 85.3206,
             "country": "Nepal", "admin1": "Bagmati", "timezone": "Asia/Kathmandu"},
            {"name": "London", "latitude": 51.5072, "longitude": -0.1276, "country": "United Kingdom", "timezone": "Europe/London"}
        ]}"#;
        let places = parse_geocoding(body).unwrap();
        assert_eq!(places.len(), 2);
        assert_eq!(places[0].id, "geo-1283240");
        assert_eq!(places[0].region, "Bagmati, Nepal");
        assert_eq!(places[0].latitude, 27.7);
        assert_eq!(places[1].id, "place-51.5--0.1");
    }

    #[test]
    fn cache_freshness_tracks_the_thirty_minute_window() {
        let weather = parse_open_meteo(
            r#"{"current":{"temperature_2m":10,"is_day":0,"precipitation":0,"weather_code":0}}"#,
        )
        .unwrap();
        let cached = CachedWeather::new(&place(), "open-meteo", weather, 1_000);
        assert!(cached.is_fresh(1_000 + WEATHER_TTL_SECONDS - 1));
        assert!(cached.is_stale(1_000 + WEATHER_TTL_SECONDS));
        assert_eq!(cached.age_seconds(1_000 + 600), 600);
        assert!(cached.matches(&place()));
        assert!(cached.matches(&Place::new("other", "Nearby", "", "UTC", 27.72, 85.31)));
        assert!(!cached.matches(&Place::new("other", "Far", "", "UTC", 0.0, 0.0)));
    }

    #[test]
    fn wmo_codes_cover_every_mood() {
        assert_eq!(mood_for_wmo(0), "clear");
        assert_eq!(mood_for_wmo(2), "partly");
        assert_eq!(mood_for_wmo(3), "overcast");
        assert_eq!(mood_for_wmo(48), "fog");
        assert_eq!(mood_for_wmo(53), "drizzle");
        assert_eq!(mood_for_wmo(63), "rain");
        assert_eq!(mood_for_wmo(75), "snow");
        assert_eq!(mood_for_wmo(96), "storm");
    }

    #[test]
    fn open_meteo_error_body_is_reported() {
        let error = parse_open_meteo(r#"{"error":true,"reason":"bad coordinate"}"#).unwrap_err();
        assert!(matches!(error, WeatherError::Parse { .. }));
    }

    fn weather(current: Option<&str>, sunrise: Option<&str>, sunset: Option<&str>) -> Weather {
        Weather {
            temperature_c: 20.0,
            high_c: None,
            low_c: None,
            mood: "clear".to_string(),
            weather_code: None,
            is_day: true,
            current_time: current.map(str::to_string),
            precipitation_mm: 0.0,
            precipitation_probability: None,
            sunrise: sunrise.map(str::to_string),
            sunset: sunset.map(str::to_string),
            hourly: Vec::new(),
        }
    }

    #[test]
    fn phase_uses_sunrise_and_sunset() {
        let at = |now| weather(Some(now), Some("06:00"), Some("18:00"));
        assert_eq!(at("00:00").phase(), Some("night"));
        assert_eq!(at("05:59").phase(), Some("night"));
        assert_eq!(at("06:00").phase(), Some("dawn"));
        assert_eq!(at("07:14").phase(), Some("dawn"));
        assert_eq!(at("07:15").phase(), Some("day"));
        assert_eq!(at("16:44").phase(), Some("day"));
        assert_eq!(at("16:45").phase(), Some("dusk"));
        assert_eq!(at("17:59").phase(), Some("dusk"));
        assert_eq!(at("18:00").phase(), Some("night"));
    }

    #[test]
    fn phase_falls_back_when_sun_times_are_unusable() {
        // Sunrise after sunset: the pair is ignored and the time-of-day heuristic is used.
        assert_eq!(
            weather(Some("10:00"), Some("20:00"), Some("06:00")).phase(),
            Some("day")
        );
        let heuristic = |now: &str| weather(Some(now), None, None).phase();
        assert_eq!(heuristic("05:30"), Some("dawn"));
        assert_eq!(heuristic("06:59"), Some("dawn"));
        assert_eq!(heuristic("07:00"), Some("day"));
        assert_eq!(heuristic("16:59"), Some("day"));
        assert_eq!(heuristic("17:00"), Some("dusk"));
        assert_eq!(heuristic("18:59"), Some("dusk"));
        assert_eq!(heuristic("19:00"), Some("night"));
        assert_eq!(heuristic("04:59"), Some("night"));
        assert_eq!(weather(None, None, None).phase(), None);
    }

    #[test]
    fn minutes_of_day_rejects_bad_times() {
        assert_eq!(minutes_of_day("00:00"), Some(0));
        assert_eq!(minutes_of_day(" 23:59 "), Some(23 * 60 + 59));
        assert_eq!(minutes_of_day("12:30:45"), Some(12 * 60 + 30));
        assert_eq!(minutes_of_day("24:00"), None);
        assert_eq!(minutes_of_day("12:60"), None);
        assert_eq!(minutes_of_day("-1:30"), None);
        assert_eq!(minutes_of_day("nope"), None);
        assert_eq!(minutes_of_day("12"), None);
    }

    #[test]
    fn now_unix_seconds_is_a_recent_epoch() {
        assert!(now_unix_seconds() > 1_700_000_000);
    }

    #[test]
    fn conditions_and_wmo_codes_cover_every_mood() {
        for (mood, text) in [
            ("clear", "Clear"),
            ("partly", "Partly cloudy"),
            ("overcast", "Overcast"),
            ("haze", "Haze"),
            ("fog", "Fog"),
            ("drizzle", "Drizzle"),
            ("rain", "Rain"),
            ("snow", "Snow"),
            ("storm", "Storm"),
        ] {
            assert_eq!(condition_for_mood(mood), text);
        }
        assert_eq!(condition_for_mood("future-mood"), "");
        assert_eq!(mood_for_wmo(1234), "partly");
        for code in [
            0, 1, 2, 3, 45, 48, 51, 53, 55, 56, 57, 61, 63, 65, 66, 67, 71, 73, 75, 77, 80, 81, 82,
            85, 86, 95, 96, 99,
        ] {
            assert_ne!(condition_for_mood(mood_for_wmo(code)), "", "code {code}");
        }
    }

    #[test]
    fn weather_accessors_round_and_default() {
        let mut weather = weather(None, None, None);
        weather.temperature_c = 18.5;
        weather.high_c = Some(21.5);
        weather.low_c = Some(-0.4);
        assert_eq!(weather.temperature_rounded(), 19);
        assert_eq!(weather.high_rounded(), Some(22));
        assert_eq!(weather.low_rounded(), Some(0));
        assert_eq!(weather.condition(), "Clear");
        weather.mood = "future".to_string();
        assert_eq!(weather.condition(), "");
        weather.high_c = None;
        weather.low_c = None;
        assert_eq!(weather.high_rounded(), None);
        assert_eq!(weather.low_rounded(), None);
    }

    #[test]
    fn place_rounding_handles_negative_coordinates() {
        let place = Place::new("spot", "P", "", "UTC", -27.7172, -85.324);
        assert_eq!(place.rounded_coordinates(), (-27.7, -85.3));
        assert_eq!(place.rounded().id, "spot");
        assert_eq!(
            Place::new("p", "P", "", "UTC", 0.04, 0.06).rounded_coordinates(),
            (0.0, 0.1)
        );
    }

    #[test]
    fn geocoding_url_trims_and_encodes_reserved_characters() {
        let url = geocoding_url("  Zürich & 'x'  ");
        assert!(url.contains("name=Z%C3%BCrich%20%26%20%27x%27"), "{url}");
        assert!(url.ends_with("count=5&language=en&format=json"));
    }

    #[test]
    fn open_meteo_rejects_malformed_documents() {
        assert!(matches!(
            parse_open_meteo("not json"),
            Err(WeatherError::Parse { .. })
        ));
        assert_eq!(
            parse_open_meteo("{}").unwrap_err().to_string(),
            "invalid weather response: missing current weather"
        );
        assert_eq!(
            parse_open_meteo(r#"{"current": {"is_day": 1}}"#)
                .unwrap_err()
                .to_string(),
            "invalid weather response: missing temperature"
        );
        // A non-string `error` field is not the provider's error format.
        assert!(matches!(
            parse_open_meteo(r#"{"error": 42}"#),
            Err(WeatherError::Parse { .. })
        ));
        // Wrong field types are reported as parse errors.
        assert!(matches!(
            parse_open_meteo(r#"{"current": {"temperature_2m": "warm"}}"#),
            Err(WeatherError::Parse { .. })
        ));
    }

    #[test]
    fn open_meteo_defaults_and_partial_hourly_are_tolerated() {
        let weather = parse_open_meteo(
            r#"{
                "current": {"temperature_2m": 5, "time": "2026-12-16T14:05"},
                "daily": {
                    "weather_code": [],
                    "temperature_2m_max": [],
                    "temperature_2m_min": [],
                    "sunrise": ["06:45"],
                    "sunset": ["2026-12-16T17:12:59"]
                },
                "hourly": {
                    "time": [null, "2026-12-16T14:00", "14:30", "14x"],
                    "precipitation_probability": [99, 40],
                    "precipitation": [9.9, 0.5]
                }
            }"#,
        )
        .unwrap();
        assert!(weather.is_day, "missing is_day defaults to daytime");
        assert_eq!(weather.mood, "partly");
        assert_eq!(weather.weather_code, None);
        assert_eq!(weather.high_c, None);
        assert_eq!(weather.low_c, None);
        assert_eq!(weather.sunrise.as_deref(), Some("06:45"));
        assert_eq!(weather.sunset.as_deref(), Some("17:12"));
        assert_eq!(weather.hourly.len(), 3);
        assert_eq!(weather.hourly[0].time, "14:00");
        assert_eq!(weather.hourly[0].precipitation_probability, Some(40.0));
        assert_eq!(weather.hourly[0].precipitation_mm, Some(0.5));
        assert_eq!(weather.hourly[1].time, "14:30");
        assert_eq!(weather.hourly[1].precipitation_probability, None);
        assert_eq!(weather.hourly[1].precipitation_mm, None);
        assert_eq!(weather.hourly[2].time, "14x");
        // The outlook follows the observation hour, not midnight.
        assert_eq!(weather.precipitation_probability, Some(40.0));

        let no_time = parse_open_meteo(
            r#"{"current":{"temperature_2m":1}, "hourly":{"time":["14:00"],"precipitation_probability":[40]}}"#,
        )
        .unwrap();
        assert_eq!(no_time.precipitation_probability, None);

        let night = parse_open_meteo(r#"{"current": {"temperature_2m": 1, "is_day": 0}}"#).unwrap();
        assert!(!night.is_day);
    }

    #[test]
    fn open_meteo_weather_code_prefers_current_then_daily() {
        let current = parse_open_meteo(
            r#"{"current":{"temperature_2m":1,"weather_code":95},"daily":{"weather_code":[3]}}"#,
        )
        .unwrap();
        assert_eq!(current.weather_code, Some(95));
        assert_eq!(current.mood, "storm");
        let daily =
            parse_open_meteo(r#"{"current":{"temperature_2m":1},"daily":{"weather_code":[71]}}"#)
                .unwrap();
        assert_eq!(daily.weather_code, Some(71));
        assert_eq!(daily.mood, "snow");
    }

    #[test]
    fn wttr_rejects_malformed_documents() {
        assert!(matches!(
            parse_wttr("nope"),
            Err(WeatherError::Parse { .. })
        ));
        assert_eq!(
            parse_wttr("{}").unwrap_err().to_string(),
            "invalid weather response: missing current condition"
        );
        assert_eq!(
            parse_wttr(r#"{"current_condition":[{}]}"#)
                .unwrap_err()
                .to_string(),
            "invalid weather response: missing temperature"
        );
        assert_eq!(
            parse_wttr(r#"{"current_condition":[{"temp_C":"warm"}]}"#)
                .unwrap_err()
                .to_string(),
            "invalid weather response: missing temperature"
        );
    }

    #[test]
    fn wttr_defaults_and_hourly_edge_cases() {
        let weather = parse_wttr(
            r#"{"current_condition":[{"temp_C":" 12.5 ","precipMM":"bad","weatherDesc":[{"value":"Mist"}]}]}"#,
        )
        .unwrap();
        assert_eq!(weather.temperature_c, 12.5);
        assert_eq!(weather.precipitation_mm, 0.0);
        assert_eq!(weather.mood, "fog");
        assert_eq!(weather.high_c, None);
        assert_eq!(weather.low_c, None);
        assert!(weather.hourly.is_empty());
        assert_eq!(weather.precipitation_probability, None);
        assert!(weather.is_day);
        assert_eq!(weather.current_time, None);
        assert_eq!(weather.sunrise, None);

        // An unparsable hour keeps an empty time; the outlook falls back to the first hour.
        let invalid_hour = parse_wttr(
            r#"{"current_condition":[{"temp_C":"1"}],"weather":[{"hourly":[{"time":"bad","chanceofrain":"42"}]}]}"#,
        )
        .unwrap();
        assert_eq!(invalid_hour.hourly.len(), 1);
        assert_eq!(invalid_hour.hourly[0].time, "");
        assert_eq!(invalid_hour.precipitation_probability, Some(42.0));

        let formatted = parse_wttr(
            r#"{"current_condition":[{"temp_C":"1"}],"weather":[{"hourly":[
                {"time":"600","chanceofrain":"42"},
                {"time":"1200","chanceofrain":"42"}
            ]}]}"#,
        )
        .unwrap();
        assert_eq!(formatted.hourly[0].time, "06:00");
        assert_eq!(formatted.hourly[1].time, "12:00");
        assert_eq!(formatted.precipitation_probability, Some(42.0));

        // Hours outside a day are dropped to an empty time.
        let out_of_range = parse_wttr(
            r#"{"current_condition":[{"temp_C":"1"}],"weather":[{"hourly":[{"time":"1260"}]}]}"#,
        )
        .unwrap();
        assert_eq!(out_of_range.hourly[0].time, "");
    }

    #[test]
    fn wttr_moods_come_from_codes_then_descriptions() {
        assert_eq!(mood_for_text(Some(113), "Rain"), "clear");
        assert_eq!(mood_for_text(Some(116), ""), "partly");
        assert_eq!(mood_for_text(Some(119), ""), "overcast");
        assert_eq!(mood_for_text(Some(122), ""), "overcast");
        assert_eq!(mood_for_text(Some(143), ""), "fog");
        assert_eq!(mood_for_text(Some(227), ""), "snow");
        assert_eq!(mood_for_text(Some(200), "Sunny"), "storm");
        assert_eq!(mood_for_text(Some(176), ""), "rain");
        // Unknown codes fall back to the description.
        assert_eq!(mood_for_text(Some(999), "Light Rain"), "rain");
        assert_eq!(mood_for_text(None, "Thunderstorm"), "storm");
        assert_eq!(mood_for_text(None, "Snow showers"), "snow");
        assert_eq!(mood_for_text(None, "Sleet"), "snow");
        assert_eq!(mood_for_text(None, "Ice pellets"), "snow");
        assert_eq!(mood_for_text(None, "Drizzle"), "drizzle");
        assert_eq!(mood_for_text(None, "Showers"), "rain");
        assert_eq!(mood_for_text(None, "Mist"), "fog");
        assert_eq!(mood_for_text(None, "Smoke"), "haze");
        assert_eq!(mood_for_text(None, "Cloudy"), "overcast");
        assert_eq!(mood_for_text(None, "Sunny"), "clear");
        assert_eq!(mood_for_text(None, "Clear"), "clear");
        assert_eq!(mood_for_text(None, "Weird"), "partly");
        assert_eq!(mood_for_text(None, ""), "partly");
    }

    #[test]
    fn geocoding_handles_errors_and_optional_fields() {
        assert!(matches!(
            parse_geocoding("nope"),
            Err(WeatherError::Parse { .. })
        ));
        assert!(parse_geocoding("{}").unwrap().is_empty());
        assert!(parse_geocoding(r#"{"results": [{"name": "X"}]}"#).is_err());
        let places = parse_geocoding(
            r#"{"results": [
                {"name": "Somewhere", "latitude": -27.7172, "longitude": -85.324,
                 "admin1": "  ", "country": "Nepal"}
            ]}"#,
        )
        .unwrap();
        assert_eq!(places.len(), 1);
        assert_eq!(places[0].id, "place--27.7--85.3");
        assert_eq!(places[0].region, "Nepal");
        assert_eq!(places[0].timezone, "UTC");
        assert_eq!(places[0].latitude, -27.7);
        assert_eq!(places[0].longitude, -85.3);
    }

    #[test]
    fn open_meteo_string_error_is_reported() {
        let error = parse_open_meteo(r#"{"error":"bad coordinate"}"#).unwrap_err();
        assert_eq!(
            error.to_string(),
            "invalid weather response: bad coordinate"
        );
    }

    #[test]
    fn wttr_outlook_prefers_the_current_hour() {
        let hour = local_hour();
        let other = (hour + 1) % 24;
        let body = format!(
            r#"{{"current_condition":[{{"temp_C":"1"}}],"weather":[{{"hourly":[
                {{"time":"{other}00","chanceofrain":"99"}},
                {{"time":"{hour:02}00","chanceofrain":"42"}}
            ]}}]}}"#
        );
        let weather = parse_wttr(&body).unwrap();
        assert_eq!(weather.precipitation_probability, Some(42.0));
    }

    #[test]
    fn cache_age_never_goes_negative_and_coordinates_match_at_the_margin() {
        let cached = CachedWeather::new(&place(), "wttr.in", weather(None, None, None), 5_000);
        assert_eq!(cached.age_seconds(4_000), 0);
        assert!(cached.is_fresh(4_000));
        assert!(cached.matches(&Place::new("near", "Near", "", "UTC", 27.85, 85.324)));
        assert!(!cached.matches(&Place::new("far", "Far", "", "UTC", 27.87, 85.324)));
        // Matching by id ignores the coordinates.
        assert!(cached.matches(&Place::new("home", "Elsewhere", "", "UTC", 0.0, 0.0)));
    }
}
