//! Media library module for Linux (Sonarr/Radarr v3, or Mediarium in their place).
//!
//! WP-B2 publishes topics `activity` and `upcoming`, both shaped as
//! `{"items":[{"title":"","sub":"","at":0,"kind":"tv|movie|err",
//! "source":"sonarr|radarr|mediarium"}],
//! "error":null}`. `activity` lists imported history entries, newest first; `upcoming`
//! lists calendar entries for the next seven days, soonest first. Both servers are
//! optional. Mediarium answers the same API under `/sonarr` and `/radarr`; when it is
//! configured, it is asked on each refresh where Sonarr or Radarr does not answer. A server
//! that cannot be reached contributes no items and a short error message that never contains
//! its URL or API key.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use glance_protocol::{Ident, Module as ModuleInfo, Topic};
use http_body_util::{BodyExt, Full};
use hyper::Request;
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use serde::Serialize;
use serde_json::Value;
use tokio::net::TcpStream;

use crate::module::{ActionPermission, BoxFuture, Module, ModuleContext};

const ACTIVITY_TOPIC: &str = "activity";
const UPCOMING_TOPIC: &str = "upcoming";
/// Both topics are refreshed together while either is wanted.
const REFRESH_INTERVAL: Duration = Duration::from_secs(5 * 60);
const ACTIVITY_TTL: Duration = Duration::from_secs(15 * 60);
const UPCOMING_TTL: Duration = Duration::from_secs(15 * 60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_REPLY_BYTES: usize = 4 * 1024 * 1024;
const MAX_ITEMS: usize = 10;
/// Days ahead for which every episode is listed.
const EPISODE_DAYS: i64 = 7;
/// Days ahead searched for premieres and movie releases.
const SONARR_DAYS: i64 = 180;
const RADARR_DAYS: i64 = 365;
/// Sonarr sends the whole series with each episode, so its calendar is read a month at a time.
const SONARR_STEP_DAYS: i64 = 30;
const MAX_UPCOMING: usize = 40;
const DAY_MS: i64 = 86_400_000;
const MEDIARIUM: &str = "mediarium";

/// Configuration for the media library module. Every server is optional.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaLibraryConfig {
    /// Sonarr base URL, such as `http://127.0.0.1:8989`.
    pub sonarr_url: Option<String>,
    /// File holding the Sonarr API key.
    pub sonarr_key_file: Option<PathBuf>,
    /// Radarr base URL, such as `http://127.0.0.1:7878`.
    pub radarr_url: Option<String>,
    /// File holding the Radarr API key.
    pub radarr_key_file: Option<PathBuf>,
    /// Mediarium base URL, such as `http://127.0.0.1:8264`. Used where Sonarr or Radarr is
    /// not configured or does not answer.
    pub mediarium_url: Option<String>,
    /// File holding an administrator's Mediarium API key; a read-only key is enough.
    pub mediarium_key_file: Option<PathBuf>,
}

/// Linux Sonarr/Radarr/Mediarium media library module.
pub struct MediaLibraryModule {
    /// In order of preference for each service.
    servers: Vec<ArrServer>,
    info: ModuleInfo,
    activity: Topic,
    upcoming: Topic,
}

impl MediaLibraryModule {
    /// Creates the module and reads the configured API key files once.
    pub fn new(config: MediaLibraryConfig) -> Result<Self, &'static str> {
        let id = Ident::parse("media_library").map_err(|_| "invalid media_library module id")?;
        let activity =
            Topic::parse(ACTIVITY_TOPIC).map_err(|_| "invalid media library activity topic")?;
        let upcoming =
            Topic::parse(UPCOMING_TOPIC).map_err(|_| "invalid media library upcoming topic")?;
        let mut servers = Vec::new();
        if let Some(server) = server_from_config(
            Service::Sonarr,
            config.sonarr_url.as_deref(),
            config.sonarr_key_file.as_deref(),
            "sonarr_api_key",
        ) {
            servers.push(server);
        }
        if let Some(server) = server_from_config(
            Service::Radarr,
            config.radarr_url.as_deref(),
            config.radarr_key_file.as_deref(),
            "radarr_api_key",
        ) {
            servers.push(server);
        }
        if let Some(server) = server_from_config(
            Service::Sonarr,
            config.mediarium_url.as_deref(),
            config.mediarium_key_file.as_deref(),
            "mediarium_api_key",
        ) {
            servers.extend(mediarium_servers(&server.base_url, &server.api_key));
        }
        let info = ModuleInfo {
            id,
            topics: vec![activity.clone(), upcoming.clone()],
            actions: Vec::new(),
        };
        Ok(Self {
            servers,
            info,
            activity,
            upcoming,
        })
    }
}

impl Module for MediaLibraryModule {
    fn info(&self) -> ModuleInfo {
        self.info.clone()
    }

    fn action_permission(&self) -> ActionPermission {
        ActionPermission::Actions
    }

    fn run(&self, ctx: ModuleContext) -> BoxFuture<'_, ()> {
        let servers = &self.servers;
        let activity = self.activity.clone();
        let upcoming = self.upcoming.clone();
        Box::pin(async move {
            loop {
                if !ctx.is_wanted(&activity) && !ctx.is_wanted(&upcoming) {
                    tokio::select! {
                        () = ctx.wanted(&activity) => {}
                        () = ctx.wanted(&upcoming) => {}
                    }
                }
                if ctx.is_wanted(&activity) {
                    let value = collect(servers, TopicKind::Activity).await;
                    ctx.publish(&activity, value, ACTIVITY_TTL);
                }
                if ctx.is_wanted(&upcoming) {
                    let value = collect(servers, TopicKind::Upcoming).await;
                    ctx.publish(&upcoming, value, UPCOMING_TTL);
                }
                tokio::time::sleep(REFRESH_INTERVAL).await;
            }
        })
    }
}

/// One server speaking the Sonarr or Radarr API. The API key is never logged or formatted.
struct ArrServer {
    service: Service,
    /// Name of the app behind the API: `sonarr`, `radarr` or `mediarium`.
    source: &'static str,
    base_url: String,
    api_key: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Service {
    Sonarr,
    Radarr,
}

impl Service {
    fn source(self) -> &'static str {
        match self {
            Self::Sonarr => "sonarr",
            Self::Radarr => "radarr",
        }
    }

    fn kind(self) -> &'static str {
        match self {
            Self::Sonarr => "tv",
            Self::Radarr => "movie",
        }
    }
}

fn server_from_config(
    service: Service,
    url: Option<&str>,
    key_file: Option<&Path>,
    key_name: &str,
) -> Option<ArrServer> {
    let url = url.map(str::trim).filter(|url| !url.is_empty())?;
    let Some(key_file) = key_file else {
        tracing::warn!(
            module = "media_library",
            key = key_name,
            "secret file is not configured; media server disabled"
        );
        return None;
    };
    let api_key = match std::fs::read_to_string(key_file) {
        Ok(text) => text.trim().to_string(),
        Err(_) => {
            tracing::warn!(
                module = "media_library",
                key = key_name,
                "secret file could not be read; media server disabled"
            );
            return None;
        }
    };
    if api_key.is_empty() {
        tracing::warn!(
            module = "media_library",
            key = key_name,
            "secret file is empty; media server disabled"
        );
        return None;
    }
    Some(ArrServer {
        service,
        source: service.source(),
        base_url: url.to_string(),
        api_key,
    })
}

/// Mediarium's stand-ins for Sonarr and Radarr, which live under paths of their own.
fn mediarium_servers(base_url: &str, api_key: &str) -> [ArrServer; 2] {
    [Service::Sonarr, Service::Radarr].map(|service| ArrServer {
        service,
        source: MEDIARIUM,
        base_url: format!("{}/{}", base_url.trim_end_matches('/'), service.source()),
        api_key: api_key.to_string(),
    })
}

#[derive(Clone, Copy)]
enum TopicKind {
    Activity,
    Upcoming,
}

/// Asks the servers of each service in order and keeps the first answer, so a server that is
/// not running is passed over for one that is.
async fn collect(servers: &[ArrServer], kind: TopicKind) -> Value {
    let mut items = Vec::new();
    let mut error = None;
    for service in [Service::Sonarr, Service::Radarr] {
        let mut failures = Vec::new();
        for server in servers.iter().filter(|server| server.service == service) {
            let fetched = match kind {
                TopicKind::Activity => fetch_history(server).await,
                TopicKind::Upcoming => fetch_calendar(server).await,
            };
            match fetched {
                Ok(fetched) => {
                    items.extend(fetched.into_iter().map(|item| MediaItem {
                        source: server.source,
                        ..item
                    }));
                    failures.clear();
                    break;
                }
                Err(fetch_error) => failures.push((server.source, fetch_error)),
            }
        }
        for (source, fetch_error) in &failures {
            tracing::warn!(
                module = "media_library",
                service = service.source(),
                source,
                error = %fetch_error,
                "media server unavailable"
            );
        }
        if let Some((source, _)) = failures.last()
            && error.is_none()
        {
            error = Some(format!("{source} unavailable"));
        }
    }
    match kind {
        TopicKind::Activity => arrange_activity(&mut items),
        TopicKind::Upcoming => arrange_upcoming(&mut items, now_ms()),
    }
    serde_json::to_value(ItemsValue { items, error }).unwrap_or(Value::Null)
}

fn arrange_activity(items: &mut Vec<MediaItem>) {
    items.sort_by_key(|item| Reverse(item.at));
    let mut seen = HashSet::new();
    items.retain(|item| seen.insert((item.title.clone(), item.sub.clone())));
    items.truncate(MAX_ITEMS);
}

/// Every episode of the coming week, then only premieres and movies, so that weekly episodes do not
/// push next season out of the list. Episodes released together become one entry.
fn arrange_upcoming(items: &mut Vec<MediaItem>, now: i64) {
    let week_end = now + EPISODE_DAYS * DAY_MS;
    items.retain(|item| {
        item.at
            .is_some_and(|at| at <= week_end || item.premiere || item.kind == "movie")
    });
    items.sort_by(|a, b| (a.at, &a.title, &a.sub).cmp(&(b.at, &b.title, &b.sub)));
    items.dedup();
    let mut merged: Vec<(MediaItem, usize)> = Vec::with_capacity(items.len());
    for item in items.drain(..) {
        match merged.last_mut() {
            Some((first, more))
                if first.kind == "tv"
                    && item.kind == "tv"
                    && first.title == item.title
                    && first.at == item.at =>
            {
                first.premiere |= item.premiere;
                *more += 1;
            }
            _ => merged.push((item, 0)),
        }
    }
    items.extend(
        merged
            .into_iter()
            .take(MAX_UPCOMING)
            .map(|(mut item, more)| {
                if more > 0 {
                    item.sub = format!("{} +{more} more", item.sub);
                }
                item
            }),
    );
}

/// One topic value: the items plus a short error when a server failed.
#[derive(Serialize)]
struct ItemsValue {
    items: Vec<MediaItem>,
    error: Option<String>,
}

/// One activity or upcoming entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct MediaItem {
    title: String,
    sub: String,
    at: Option<i64>,
    kind: &'static str,
    source: &'static str,
    /// Sonarr's series type is anime.
    anime: bool,
    /// First episode of a season.
    premiere: bool,
}

impl MediaItem {
    fn new(service: Service, title: String, sub: String, at: Option<i64>) -> Self {
        if title.is_empty() {
            Self {
                title: "Unreadable entry".to_string(),
                sub,
                at,
                kind: "err",
                source: service.source(),
                anime: false,
                premiere: false,
            }
        } else {
            Self {
                title,
                sub,
                at,
                kind: service.kind(),
                source: service.source(),
                anime: false,
                premiere: false,
            }
        }
    }
}

async fn fetch_history(server: &ArrServer) -> Result<Vec<MediaItem>, MediaLibraryError> {
    let detail = match server.service {
        Service::Sonarr => "&includeSeries=true&includeEpisode=true",
        Service::Radarr => "&includeMovie=true",
    };
    let path = format!(
        "/api/v3/history?pageSize={MAX_ITEMS}&sortKey=date&sortDirection=descending&eventType=3{detail}"
    );
    let value = fetch_json(server, &path).await?;
    parse_history(server.service, &value)
}

async fn fetch_calendar(server: &ArrServer) -> Result<Vec<MediaItem>, MediaLibraryError> {
    let now = now_ms();
    let (days, step, include) = match server.service {
        Service::Sonarr => (SONARR_DAYS, SONARR_STEP_DAYS, "&includeSeries=true"),
        Service::Radarr => (RADARR_DAYS, RADARR_DAYS, ""),
    };
    let mut items = Vec::new();
    let mut from = 0;
    while from < days {
        let (start, end) = utc_date_range(now, from, from + step);
        let path = format!("/api/v3/calendar?start={start}&end={end}{include}");
        let value = fetch_json(server, &path).await?;
        items.append(&mut parse_calendar(server.service, &value, now)?);
        from += step;
    }
    Ok(items)
}

fn parse_history(service: Service, value: &Value) -> Result<Vec<MediaItem>, MediaLibraryError> {
    let records = value
        .get("records")
        .and_then(Value::as_array)
        .ok_or(MediaLibraryError::InvalidJson)?;
    let mut items = Vec::with_capacity(records.len());
    for record in records {
        let Some(object) = record.as_object() else {
            continue;
        };
        let at = object
            .get("date")
            .and_then(Value::as_str)
            .and_then(parse_timestamp_ms);
        let (title, sub) = match service {
            Service::Sonarr => {
                let title = object
                    .get("series")
                    .and_then(|series| series.get("title"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let sub = object
                    .get("episode")
                    .and_then(Value::as_object)
                    .map(|episode| {
                        format!(
                            "S{:02}E{:02}",
                            integer(episode, "seasonNumber"),
                            integer(episode, "episodeNumber")
                        )
                    })
                    .unwrap_or_default();
                (title, sub)
            }
            Service::Radarr => {
                let movie = object.get("movie");
                let title = movie
                    .and_then(|movie| movie.get("title"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let sub = movie
                    .and_then(|movie| movie.get("year"))
                    .map(year_text)
                    .unwrap_or_default();
                (title, sub)
            }
        };
        items.push(MediaItem::new(service, title, sub, at));
    }
    Ok(items)
}

fn parse_calendar(
    service: Service,
    value: &Value,
    now: i64,
) -> Result<Vec<MediaItem>, MediaLibraryError> {
    let today = now - now.rem_euclid(DAY_MS);
    let events = value.as_array().ok_or(MediaLibraryError::InvalidJson)?;
    let mut items = Vec::with_capacity(events.len());
    for event in events {
        let Some(object) = event.as_object() else {
            continue;
        };
        let mut anime = false;
        let mut premiere = false;
        let (title, sub, at) = match service {
            Service::Sonarr => {
                let title = object
                    .get("series")
                    .and_then(|series| series.get("title"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let season = integer(object, "seasonNumber");
                let episode = integer(object, "episodeNumber");
                premiere = season > 0 && episode == 1;
                anime = object
                    .get("series")
                    .and_then(|series| series.get("seriesType"))
                    .and_then(Value::as_str)
                    == Some("anime");
                let episode_title = object.get("title").and_then(Value::as_str).unwrap_or("");
                let code = format!("S{season:02}E{episode:02}");
                let sub = if episode_title.is_empty() {
                    code
                } else {
                    format!("{code} · {episode_title}")
                };
                let at = object
                    .get("airDateUtc")
                    .and_then(Value::as_str)
                    .and_then(parse_timestamp_ms);
                (title, sub, at)
            }
            Service::Radarr => {
                // A disc release of a movie that is already in the library is no news.
                if object.get("hasFile").and_then(Value::as_bool) == Some(true) {
                    continue;
                }
                let title = object
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let next = [
                    ("inCinemas", "In cinemas"),
                    ("digitalRelease", "Digital"),
                    ("physicalRelease", "Disc"),
                ]
                .into_iter()
                .filter_map(|(field, label)| {
                    let at = object
                        .get(field)
                        .and_then(Value::as_str)
                        .and_then(parse_timestamp_ms)?;
                    (at >= today).then_some((at, label))
                })
                .min_by_key(|(at, _)| *at);
                let year = object.get("year").map(year_text).unwrap_or_default();
                let sub = match next {
                    Some((_, label)) if year.is_empty() => label.to_string(),
                    Some((_, label)) => format!("{year} · {label}"),
                    None => year,
                };
                let at = next.map(|(at, _)| at);
                (title, sub, at)
            }
        };
        let Some(at) = at else {
            continue;
        };
        items.push(MediaItem {
            anime,
            premiere,
            ..MediaItem::new(service, title, sub, Some(at))
        });
    }
    Ok(items)
}

fn integer(object: &serde_json::Map<String, Value>, key: &str) -> i64 {
    object.get(key).and_then(Value::as_i64).unwrap_or(0)
}

fn year_text(value: &Value) -> String {
    match value {
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.clone(),
        _ => String::new(),
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

fn utc_date_range(now_ms: i64, from: i64, to: i64) -> (String, String) {
    let days = now_ms.div_euclid(DAY_MS);
    (date_text(days + from), date_text(days + to))
}

fn date_text(days: i64) -> String {
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Parses an ISO 8601/RFC 3339 timestamp into Unix milliseconds.
fn parse_timestamp_ms(text: &str) -> Option<i64> {
    let text = text.trim();
    let (date, rest) = text.split_once('T')?;
    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: u32 = date_parts.next()?.parse().ok()?;
    let day: u32 = date_parts.next()?.parse().ok()?;
    if date_parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let (time, offset_seconds) = split_offset(rest)?;
    let mut time_parts = time.split(':');
    let hour: i64 = time_parts.next()?.parse().ok()?;
    let minute: i64 = time_parts.next()?.parse().ok()?;
    let seconds = time_parts.next()?;
    if time_parts.next().is_some() {
        return None;
    }
    let (second_text, fraction) = seconds.split_once('.').unwrap_or((seconds, ""));
    let second: i64 = second_text.parse().ok()?;
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let millis = if fraction.is_empty() {
        0
    } else {
        if !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let mut digits = fraction.chars().take(3).collect::<String>();
        while digits.len() < 3 {
            digits.push('0');
        }
        digits.parse::<i64>().ok()?
    };
    let days = days_from_civil(year, month, day);
    Some((days * 86_400 + hour * 3_600 + minute * 60 + second - offset_seconds) * 1_000 + millis)
}

fn split_offset(rest: &str) -> Option<(&str, i64)> {
    if let Some(time) = rest.strip_suffix('Z') {
        return Some((time, 0));
    }
    if let Some(index) = rest.rfind(['+', '-']) {
        let (time, offset) = rest.split_at(index);
        let sign = if offset.starts_with('-') { -1 } else { 1 };
        let offset = &offset[1..];
        let (hours, minutes) = offset.split_once(':')?;
        let hours: i64 = hours.parse().ok()?;
        let minutes: i64 = minutes.parse().ok()?;
        if hours > 23 || minutes > 59 {
            return None;
        }
        return Some((time, sign * (hours * 3_600 + minutes * 60)));
    }
    Some((rest, 0))
}

/// Days since 1970-01-01 for a proleptic Gregorian date.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = (i64::from(month) + 9) % 12;
    let day_of_year = (153 * month_prime + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Proleptic Gregorian date for days since 1970-01-01.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    (year + i64::from(month <= 2), month as u32, day as u32)
}

/// Error talking to one media server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MediaLibraryError {
    /// Configured URL is not a plain HTTP URL.
    #[error("media server URL is invalid")]
    InvalidUrl,
    /// Connection, timeout or HTTP transport failed.
    #[error("media server is unreachable")]
    Unreachable,
    /// Server returned a non-success status.
    #[error("media server returned an error status")]
    Status,
    /// Reply body was larger than allowed.
    #[error("media server reply was too large")]
    TooLarge,
    /// Reply was not the expected JSON shape.
    #[error("media server reply was not valid JSON")]
    InvalidJson,
}

async fn fetch_json(server: &ArrServer, path: &str) -> Result<Value, MediaLibraryError> {
    let body = tokio::time::timeout(REQUEST_TIMEOUT, fetch_body(server, path))
        .await
        .map_err(|_| MediaLibraryError::Unreachable)??;
    serde_json::from_slice(&body).map_err(|_| MediaLibraryError::InvalidJson)
}

async fn fetch_body(server: &ArrServer, path: &str) -> Result<Vec<u8>, MediaLibraryError> {
    let base: hyper::Uri = server
        .base_url
        .parse()
        .map_err(|_| MediaLibraryError::InvalidUrl)?;
    if base.scheme_str() != Some("http") {
        return Err(MediaLibraryError::InvalidUrl);
    }
    let host = base.host().ok_or(MediaLibraryError::InvalidUrl)?;
    let port = base.port_u16().unwrap_or(80);
    let base_path = base.path().trim_end_matches('/');
    let request_uri: hyper::Uri = format!("{base_path}{path}")
        .parse()
        .map_err(|_| MediaLibraryError::InvalidUrl)?;
    let bracketed_host = if host.starts_with('[') || !host.contains(':') {
        host.to_string()
    } else {
        format!("[{host}]")
    };
    let host_header = match base.port_u16() {
        Some(port) => format!("{bracketed_host}:{port}"),
        None => bracketed_host,
    };
    let connect_host = host.trim_start_matches('[').trim_end_matches(']');

    let stream = TcpStream::connect((connect_host, port))
        .await
        .map_err(|_| MediaLibraryError::Unreachable)?;
    let io = TokioIo::new(stream);
    let (mut sender, connection) = hyper::client::conn::http1::handshake(io)
        .await
        .map_err(|_| MediaLibraryError::Unreachable)?;
    let connection_task = tokio::spawn(async move {
        let _ = connection.await;
    });
    let result = async {
        let request = Request::builder()
            .method("GET")
            .uri(request_uri)
            .header("Host", host_header)
            .header("Accept", "application/json")
            .header("X-Api-Key", server.api_key.as_str())
            .body(Full::new(Bytes::new()))
            .map_err(|_| MediaLibraryError::Unreachable)?;
        let response = sender
            .send_request(request)
            .await
            .map_err(|_| MediaLibraryError::Unreachable)?;
        if !response.status().is_success() {
            return Err(MediaLibraryError::Status);
        }
        if let Some(length) = response.headers().get("content-length")
            && let Ok(text) = length.to_str()
            && let Ok(value) = text.trim().parse::<usize>()
            && value > MAX_REPLY_BYTES
        {
            return Err(MediaLibraryError::TooLarge);
        }
        let mut body = response.into_body();
        let mut bytes = Vec::new();
        while let Some(frame) = body.frame().await {
            let frame = frame.map_err(|_| MediaLibraryError::Unreachable)?;
            if let Some(data) = frame.data_ref() {
                if bytes.len().saturating_add(data.len()) > MAX_REPLY_BYTES {
                    return Err(MediaLibraryError::TooLarge);
                }
                bytes.extend_from_slice(data);
            }
        }
        Ok(bytes)
    }
    .await;
    connection_task.abort();
    result
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn value(text: &str) -> Value {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn module_metadata_declares_both_topics() {
        let module = MediaLibraryModule::new(MediaLibraryConfig::default()).unwrap();
        let info = module.info();
        assert_eq!(info.id.as_str(), "media_library");
        assert_eq!(info.topics.len(), 2);
        assert_eq!(info.topics[0].as_str(), "activity");
        assert_eq!(info.topics[1].as_str(), "upcoming");
        assert!(info.actions.is_empty());
    }

    #[test]
    fn key_file_is_trimmed_and_missing_key_disables_server() {
        let path = std::env::temp_dir().join(format!(
            "glance-media-library-{}-{}.key",
            std::process::id(),
            now_ms()
        ));
        std::fs::write(&path, "  secret-key \n").unwrap();
        let server = server_from_config(
            Service::Sonarr,
            Some("http://127.0.0.1:8989"),
            Some(&path),
            "k",
        )
        .unwrap();
        assert_eq!(server.api_key, "secret-key");
        assert_eq!(server.base_url, "http://127.0.0.1:8989");
        std::fs::remove_file(&path).unwrap();
        assert!(
            server_from_config(
                Service::Sonarr,
                Some("http://127.0.0.1:8989"),
                Some(&path),
                "k"
            )
            .is_none()
        );
        assert!(server_from_config(Service::Sonarr, None, Some(&path), "k").is_none());
        assert!(
            server_from_config(Service::Sonarr, Some("http://127.0.0.1:8989"), None, "k").is_none()
        );
    }

    #[test]
    fn sonarr_history_is_newest_first_and_deduplicated() {
        let body = value(
            r#"{"records":[
                {"date":"2024-01-02T03:04:05Z","series":{"title":"Show B"},"episode":{"seasonNumber":2,"episodeNumber":3}},
                {"date":"2024-01-03T00:00:00Z","series":{"title":"Show A"},"episode":{"seasonNumber":1,"episodeNumber":1}},
                {"date":"2024-01-01T00:00:00Z","series":{"title":"Show A"},"episode":{"seasonNumber":1,"episodeNumber":1}},
                {"date":"not-a-date","series":{"title":"Show C"},"episode":{"seasonNumber":4,"episodeNumber":5}}
            ]}"#,
        );
        let mut items = parse_history(Service::Sonarr, &body).unwrap();
        arrange_activity(&mut items);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].title, "Show A");
        assert_eq!(items[0].sub, "S01E01");
        assert_eq!(items[0].kind, "tv");
        assert_eq!(items[0].source, "sonarr");
        assert_eq!(items[0].at, Some(1_704_240_000_000));
        assert_eq!(items[1].title, "Show B");
        assert_eq!(items[1].at, Some(1_704_164_645_000));
        assert_eq!(items[2].title, "Show C");
        assert_eq!(items[2].at, None);
    }

    #[test]
    fn radarr_history_uses_movie_title_and_year() {
        let body = value(
            r#"{"records":[
                {"date":"2024-01-04T00:00:00Z","movie":{"title":"Movie","year":2022}}
            ]}"#,
        );
        let items = parse_history(Service::Radarr, &body).unwrap();
        assert_eq!(items[0].title, "Movie");
        assert_eq!(items[0].sub, "2022");
        assert_eq!(items[0].kind, "movie");
        assert_eq!(items[0].source, "radarr");
    }

    #[test]
    fn sonarr_calendar_formats_episode_and_skips_missing_dates() {
        let body = value(
            r#"[
                {"series":{"title":"Show"},"seasonNumber":1,"episodeNumber":2,"title":"Ep","airDateUtc":"2024-01-05T20:00:00Z"},
                {"series":{"title":"No Air"},"seasonNumber":2,"episodeNumber":1}
            ]"#,
        );
        let mut items = parse_calendar(Service::Sonarr, &body, 1_704_164_645_000).unwrap();
        arrange_upcoming(&mut items, 1_704_164_645_000);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Show");
        assert_eq!(items[0].sub, "S01E02 · Ep");
        assert_eq!(items[0].at, Some(1_704_484_800_000));
    }

    #[test]
    fn radarr_calendar_takes_the_next_release_and_skips_owned_movies() {
        let body = value(
            r#"[
                {"title":"A","year":2020,"digitalRelease":"2024-02-01T00:00:00Z","physicalRelease":"2024-01-15T00:00:00Z","inCinemas":"2023-12-01T00:00:00Z"},
                {"title":"B","year":2021,"physicalRelease":null,"inCinemas":"2024-01-10T00:00:00Z"},
                {"title":"C","year":2022},
                {"title":"Owned","year":2023,"hasFile":true,"physicalRelease":"2024-01-20T00:00:00Z"}
            ]"#,
        );
        let now = 1_704_164_645_000;
        let mut items = parse_calendar(Service::Radarr, &body, now).unwrap();
        arrange_upcoming(&mut items, now);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "B");
        assert_eq!(items[0].sub, "2021 · In cinemas");
        assert_eq!(items[0].kind, "movie");
        assert_eq!(items[1].title, "A");
        assert_eq!(items[1].sub, "2020 · Disc");
        assert_eq!(items[1].at, Some(1_705_276_800_000));
    }

    #[test]
    fn later_weeks_keep_only_premieres_and_batches_become_one_entry() {
        let body = value(
            r#"[
                {"series":{"title":"Frieren","seriesType":"anime"},"seasonNumber":2,"episodeNumber":5,"title":"","airDateUtc":"2024-01-05T15:00:00Z"},
                {"series":{"title":"Weekly","seriesType":"standard"},"seasonNumber":3,"episodeNumber":9,"title":"","airDateUtc":"2024-02-05T15:00:00Z"},
                {"series":{"title":"Batch"},"seasonNumber":2,"episodeNumber":2,"title":"Two","airDateUtc":"2024-03-01T08:00:00Z"},
                {"series":{"title":"Batch"},"seasonNumber":2,"episodeNumber":1,"title":"One","airDateUtc":"2024-03-01T08:00:00Z"},
                {"series":{"title":"Special"},"seasonNumber":0,"episodeNumber":1,"title":"","airDateUtc":"2024-03-02T08:00:00Z"}
            ]"#,
        );
        let now = 1_704_164_645_000;
        let mut items = parse_calendar(Service::Sonarr, &body, now).unwrap();
        // A month boundary can bring the same entry twice.
        items.extend(items.clone());
        arrange_upcoming(&mut items, now);
        assert_eq!(items.len(), 2);
        assert!(items[0].anime && !items[0].premiere);
        assert_eq!(items[1].title, "Batch");
        assert_eq!(items[1].sub, "S02E01 · One");
        assert!(items[1].premiere && !items[1].anime);

        let near = 1_709_200_000_000;
        let mut items = parse_calendar(Service::Sonarr, &body, near).unwrap();
        items.retain(|item| item.title == "Batch");
        arrange_upcoming(&mut items, near);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].sub, "S02E01 · One +1 more");
        assert!(items[0].premiere);
    }

    #[test]
    fn entries_are_limited() {
        let mut activity = (0..12)
            .map(|index| MediaItem {
                title: format!("t{index}"),
                sub: String::new(),
                at: Some(i64::from(index)),
                kind: "tv",
                source: "sonarr",
                anime: false,
                premiere: false,
            })
            .collect::<Vec<_>>();
        arrange_activity(&mut activity);
        assert_eq!(activity.len(), 10);
        assert_eq!(activity[0].title, "t11");
        assert_eq!(activity[9].title, "t2");

        let mut upcoming = (0..50)
            .map(|index| MediaItem {
                title: format!("t{index}"),
                sub: String::new(),
                at: Some(i64::from(49 - index)),
                kind: "movie",
                source: "radarr",
                anime: false,
                premiere: false,
            })
            .collect::<Vec<_>>();
        arrange_upcoming(&mut upcoming, 0);
        assert_eq!(upcoming.len(), MAX_UPCOMING);
        assert_eq!(upcoming[0].title, "t49");
        assert_eq!(upcoming[39].title, "t10");
    }

    #[test]
    fn unreadable_entry_becomes_error_kind() {
        let item = MediaItem::new(Service::Radarr, String::new(), "2020".to_string(), None);
        assert_eq!(item.title, "Unreadable entry");
        assert_eq!(item.kind, "err");
        assert_eq!(item.source, "radarr");
    }

    #[test]
    fn bad_json_shape_is_an_error() {
        assert_eq!(
            parse_history(Service::Sonarr, &json!({"records": "no"})).unwrap_err(),
            MediaLibraryError::InvalidJson
        );
        assert_eq!(
            parse_calendar(Service::Radarr, &json!({"not": "array"}), 0).unwrap_err(),
            MediaLibraryError::InvalidJson
        );
    }

    #[test]
    fn topic_value_shape() {
        let empty = serde_json::to_value(ItemsValue {
            items: Vec::new(),
            error: None,
        })
        .unwrap();
        assert_eq!(empty, json!({"items": [], "error": null}));
        let failed = serde_json::to_value(ItemsValue {
            items: Vec::new(),
            error: Some("sonarr unavailable".to_string()),
        })
        .unwrap();
        assert_eq!(failed, json!({"items": [], "error": "sonarr unavailable"}));
    }

    #[test]
    fn timestamps_parse_with_fraction_and_offset() {
        assert_eq!(
            parse_timestamp_ms("2024-01-02T03:04:05Z"),
            Some(1_704_164_645_000)
        );
        assert_eq!(
            parse_timestamp_ms("2024-01-02T03:04:05.250+02:00"),
            Some(1_704_157_445_250)
        );
        assert_eq!(
            parse_timestamp_ms("2024-01-02T03:04:05.5-01:30"),
            Some(1_704_170_045_500)
        );
        assert_eq!(parse_timestamp_ms("not a date"), None);
        assert_eq!(parse_timestamp_ms("2024-13-02T03:04:05Z"), None);
        assert_eq!(parse_timestamp_ms("2024-01-02T25:04:05Z"), None);
    }

    #[test]
    fn calendar_range_is_today_to_seven_days() {
        assert_eq!(
            utc_date_range(1_704_164_645_000, 0, 7),
            ("2024-01-02".to_string(), "2024-01-09".to_string())
        );
    }

    #[tokio::test]
    async fn request_sends_api_key_and_reads_json() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buffer = [0u8; 512];
            loop {
                let read = stream.read(&mut buffer).await.unwrap();
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..read]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}",
                )
                .await
                .unwrap();
            String::from_utf8(request).unwrap()
        });
        let server = ArrServer {
            service: Service::Sonarr,
            source: "sonarr",
            base_url: format!("http://{addr}"),
            api_key: "test-key".to_string(),
        };
        let reply = fetch_json(&server, "/api/v3/history?pageSize=1")
            .await
            .unwrap();
        assert_eq!(reply["ok"], true);
        let request = task.await.unwrap();
        assert!(
            request.starts_with("GET /api/v3/history?pageSize=1 "),
            "{request}"
        );
        assert!(request.to_ascii_lowercase().contains("x-api-key: test-key"));
    }

    #[test]
    fn service_labels_and_year_text() {
        assert_eq!(Service::Sonarr.source(), "sonarr");
        assert_eq!(Service::Sonarr.kind(), "tv");
        assert_eq!(Service::Radarr.source(), "radarr");
        assert_eq!(Service::Radarr.kind(), "movie");
        assert_eq!(year_text(&json!(2020)), "2020");
        assert_eq!(year_text(&json!("2021")), "2021");
        assert_eq!(year_text(&json!(null)), "");
    }

    #[test]
    fn integer_reads_numbers_only() {
        let object = json!({"seasonNumber": 3, "text": "x"})
            .as_object()
            .unwrap()
            .clone();
        assert_eq!(integer(&object, "seasonNumber"), 3);
        assert_eq!(integer(&object, "text"), 0);
        assert_eq!(integer(&object, "missing"), 0);
    }

    #[test]
    fn timestamp_rejects_bad_offsets_and_fractions() {
        assert_eq!(
            parse_timestamp_ms("2024-01-02T03:04:05"),
            parse_timestamp_ms("2024-01-02T03:04:05Z")
        );
        assert_eq!(parse_timestamp_ms("2024-01-02T03:04:05+25:00"), None);
        assert_eq!(parse_timestamp_ms("2024-01-02T03:04:05+02"), None);
        assert_eq!(parse_timestamp_ms("2024-01-02T03:04:05.12xZ"), None);
        assert_eq!(parse_timestamp_ms("2024-01-02T03:04:05:06Z"), None);
        assert_eq!(parse_timestamp_ms("2024-01-02"), None);
        assert_eq!(parse_timestamp_ms("2024-01-02T03:04Z"), None);
    }

    #[test]
    fn civil_dates_round_trip_before_and_after_1970() {
        for days in [-800_000i64, -1, 0, 1, 19_000, 800_000] {
            let (year, month, day) = civil_from_days(days);
            assert_eq!(days_from_civil(year, month, day), days);
        }
        assert_eq!(date_text(0), "1970-01-01");
        assert_eq!(date_text(-1), "1969-12-31");
        assert_eq!(
            utc_date_range(0, 0, 7),
            ("1970-01-01".to_string(), "1970-01-08".to_string())
        );
    }

    #[test]
    fn non_object_records_and_events_are_skipped() {
        let history = json!({"records": [1, "x", {"movie": {"title": "M", "year": "2020"}}]});
        let items = parse_history(Service::Radarr, &history).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].sub, "2020");
        let calendar =
            json!([1, "x", {"title": "T", "year": 2020, "digitalRelease": "2024-02-01T00:00:00Z"}]);
        let items = parse_calendar(Service::Radarr, &calendar, 0).unwrap();
        assert_eq!(items.len(), 1);
    }

    #[tokio::test]
    async fn unreachable_server_contributes_an_error() {
        let server = ArrServer {
            service: Service::Sonarr,
            source: "sonarr",
            base_url: "http://127.0.0.1:1".to_string(),
            api_key: "k".to_string(),
        };
        let value = collect(std::slice::from_ref(&server), TopicKind::Activity).await;
        assert_eq!(value["items"], json!([]));
        assert_eq!(value["error"], "sonarr unavailable");
        let value = collect(&[], TopicKind::Upcoming).await;
        assert_eq!(value, json!({"items": [], "error": null}));
    }

    #[tokio::test]
    async fn non_http_urls_fail_before_connecting() {
        let server = ArrServer {
            service: Service::Radarr,
            source: "radarr",
            base_url: "https://127.0.0.1:1".to_string(),
            api_key: "k".to_string(),
        };
        assert_eq!(
            fetch_json(&server, "/x").await.unwrap_err(),
            MediaLibraryError::InvalidUrl
        );
        let server = ArrServer {
            base_url: "not a url".to_string(),
            ..server
        };
        assert_eq!(
            fetch_json(&server, "/x").await.unwrap_err(),
            MediaLibraryError::InvalidUrl
        );
    }

    #[tokio::test]
    async fn collect_reads_history_from_a_local_server() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buffer = [0u8; 512];
            loop {
                let read = stream.read(&mut buffer).await.unwrap();
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..read]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            let body = r#"{"records":[{"date":"2024-01-02T03:04:05Z","movie":{"title":"Movie","year":2022}}]}"#;
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(reply.as_bytes()).await.unwrap();
            String::from_utf8(request).unwrap()
        });
        let server = ArrServer {
            service: Service::Radarr,
            source: "radarr",
            base_url: format!("http://{addr}"),
            api_key: "k".to_string(),
        };
        let value = collect(&[server], TopicKind::Activity).await;
        assert_eq!(value["items"][0]["title"], "Movie");
        assert_eq!(value["items"][0]["sub"], "2022");
        assert_eq!(value["error"], Value::Null);
        let request = task.await.unwrap();
        assert!(request.contains("/api/v3/history?"), "{request}");
        assert!(request.contains("includeMovie=true"));
    }

    /// Answers every request with `body` and returns the paths asked for so far.
    async fn arr_stub(
        body: &'static str,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let paths = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = paths.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut request = Vec::new();
                let mut buffer = [0u8; 512];
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    let read = stream.read(&mut buffer).await.unwrap();
                    if read == 0 {
                        break;
                    }
                    request.extend_from_slice(&buffer[..read]);
                }
                let text = String::from_utf8(request).unwrap();
                let path = text.split(' ').nth(1).unwrap_or_default();
                let path = path.split('?').next().unwrap_or_default().to_string();
                seen.lock().unwrap().push(path);
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(reply.as_bytes()).await.unwrap();
            }
        });
        (url, paths)
    }

    fn direct(service: Service, base_url: &str) -> ArrServer {
        ArrServer {
            service,
            source: service.source(),
            base_url: base_url.to_string(),
            api_key: "k".to_string(),
        }
    }

    const BOTH_HISTORIES: &str = r#"{"records":[{"date":"2024-01-02T03:04:05Z",
        "series":{"title":"Show"},"episode":{"seasonNumber":1,"episodeNumber":2},
        "movie":{"title":"Movie","year":2022}}]}"#;

    #[tokio::test]
    async fn mediarium_answers_when_the_arr_apps_do_not() {
        let (url, paths) = arr_stub(BOTH_HISTORIES).await;
        let mut servers = vec![
            direct(Service::Sonarr, "http://127.0.0.1:1"),
            direct(Service::Radarr, "http://127.0.0.1:1"),
        ];
        servers.extend(mediarium_servers(&format!("{url}/"), "k"));
        let value = collect(&servers, TopicKind::Activity).await;
        assert_eq!(value["error"], Value::Null);
        let items = value["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|item| item["source"] == "mediarium"));
        assert!(items.iter().any(|item| item["kind"] == "tv"));
        assert!(items.iter().any(|item| item["kind"] == "movie"));
        assert_eq!(
            *paths.lock().unwrap(),
            ["/sonarr/api/v3/history", "/radarr/api/v3/history"]
        );
    }

    #[tokio::test]
    async fn a_running_arr_app_is_preferred_to_mediarium() {
        let (sonarr, _) = arr_stub(BOTH_HISTORIES).await;
        let (mediarium, paths) = arr_stub(BOTH_HISTORIES).await;
        let mut servers = vec![direct(Service::Sonarr, &sonarr)];
        servers.extend(mediarium_servers(&mediarium, "k"));
        let value = collect(&servers, TopicKind::Activity).await;
        let items = value["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        for item in items {
            let source = if item["kind"] == "tv" {
                "sonarr"
            } else {
                "mediarium"
            };
            assert_eq!(item["source"], source);
        }
        assert_eq!(*paths.lock().unwrap(), ["/radarr/api/v3/history"]);
    }

    #[tokio::test]
    async fn error_names_the_last_server_when_none_answers() {
        let mut servers = vec![direct(Service::Sonarr, "http://127.0.0.1:1")];
        servers.extend(mediarium_servers("http://127.0.0.1:1", "k"));
        let value = collect(&servers, TopicKind::Activity).await;
        assert_eq!(
            value,
            json!({"items": [], "error": "mediarium unavailable"})
        );
    }
}
