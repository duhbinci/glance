//! Downloads module for Linux (qBittorrent WebUI API v2).
//!
//! While a phone subscribes, topic `downloads` carries
//! `{"configured":true,"downBps":0,"upBps":0,"active":[{"name":"","progress":0.5,
//! "downBps":0,"etaSec":null,"state":"downloading"}],"error":null}`.
//!
//! The WebUI is spoken with the small `hyper` HTTP/1 client already used by the
//! Docker module. When credentials are configured the module logs in first (the
//! `SID` cookie) and then reads `/api/v2/transfer/info` and the five fastest
//! unfinished torrents from `/api/v2/torrents/info`. Nothing here touches a Linux
//! API, so the file also compiles on Windows.

use std::path::PathBuf;
use std::time::Duration;

use glance_protocol::{Ident, Module as ModuleInfo, Topic};
use http_body_util::{BodyExt, Full};
use hyper::Request;
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use serde::Serialize;
use serde_json::Value;
use tokio::net::TcpStream;

use crate::module::{ActionPermission, BoxFuture, Module, ModuleContext};

const DOWNLOADS_TOPIC: &str = "downloads";
const DOWNLOADS_INTERVAL: Duration = Duration::from_secs(15);
const DOWNLOADS_TTL: Duration = Duration::from_secs(30);
/// Whole request limit for one WebUI call.
pub const DOWNLOADS_REQUEST_TIMEOUT: Duration = Duration::from_secs(4);
/// Maximum reply body accepted from the WebUI.
pub const DOWNLOADS_MAX_REPLY_BYTES: usize = 1024 * 1024;
const MAX_ACTIVE: usize = 5;
const MAX_NAME_CHARS: usize = 200;
const MAX_STATE_CHARS: usize = 64;
/// qBittorrent reports this eta for "unknown" (about 100 days).
const INFINITE_ETA_SEC: i64 = 8_640_000;
const DEFAULT_USERNAME: &str = "admin";

/// Configuration for the downloads module.
#[derive(Clone, Debug, Default)]
pub struct DownloadsConfig {
    /// qBittorrent WebUI base URL, such as `http://127.0.0.1:8080`.
    pub url: String,
    /// WebUI user name; defaults to `admin` when a password is configured.
    pub username: Option<String>,
    /// File holding the WebUI password; the module runs without login when absent.
    pub password_file: Option<PathBuf>,
}

/// qBittorrent downloads module.
pub struct DownloadsModule {
    config: DownloadsConfig,
    info: ModuleInfo,
    topic: Topic,
}

impl DownloadsModule {
    /// Creates a downloads module from config.
    pub fn new(config: DownloadsConfig) -> Result<Self, &'static str> {
        let id = Ident::parse("downloads").map_err(|_| "invalid downloads module id")?;
        let topic = Topic::parse(DOWNLOADS_TOPIC).map_err(|_| "invalid downloads topic")?;
        let info = ModuleInfo {
            id,
            topics: vec![topic.clone()],
            actions: Vec::new(),
        };
        Ok(Self {
            config,
            info,
            topic,
        })
    }
}

impl Module for DownloadsModule {
    fn info(&self) -> ModuleInfo {
        self.info.clone()
    }

    fn action_permission(&self) -> ActionPermission {
        ActionPermission::Actions
    }

    fn run(&self, ctx: ModuleContext) -> BoxFuture<'_, ()> {
        let config = self.config.clone();
        let topic = self.topic.clone();
        Box::pin(async move {
            let credentials = resolve_credentials(&config).await;
            let secret_failed = config.password_file.is_some() && credentials.is_none();
            let configured = !config.url.trim().is_empty() && !secret_failed;
            if !configured {
                tracing::info!(module = "downloads", "downloads module is not configured");
            }
            let mut last_ok: Option<bool> = None;
            loop {
                ctx.wanted(&topic).await;
                while ctx.is_wanted(&topic) {
                    if !configured {
                        ctx.publish(&topic, error_value(false, "unconfigured"), DOWNLOADS_TTL);
                    } else {
                        match fetch_downloads(&config.url, credentials.as_ref()).await {
                            Ok(snapshot) => {
                                if last_ok != Some(true) {
                                    tracing::info!(module = "downloads", "qBittorrent reachable");
                                    last_ok = Some(true);
                                }
                                ctx.publish(&topic, snapshot.into_value(), DOWNLOADS_TTL);
                            }
                            Err(error) => {
                                if last_ok != Some(false) {
                                    tracing::warn!(module = "downloads", error = %error, "qBittorrent unavailable");
                                    last_ok = Some(false);
                                }
                                ctx.publish(
                                    &topic,
                                    error_value(true, error_text(error)),
                                    DOWNLOADS_TTL,
                                );
                            }
                        }
                    }
                    tokio::time::sleep(DOWNLOADS_INTERVAL).await;
                }
                last_ok = None;
            }
        })
    }
}

/// WebUI credentials read from the password file.
struct Credentials {
    username: String,
    password: String,
}

async fn resolve_credentials(config: &DownloadsConfig) -> Option<Credentials> {
    let path = config.password_file.as_ref()?;
    let password = match tokio::fs::read_to_string(path).await {
        Ok(text) => text.trim().to_string(),
        Err(_) => {
            tracing::warn!(
                module = "downloads",
                key = "password_file",
                "downloads secret could not be read"
            );
            return None;
        }
    };
    if password.is_empty() {
        tracing::warn!(
            module = "downloads",
            key = "password_file",
            "downloads secret is empty"
        );
        return None;
    }
    Some(Credentials {
        username: config
            .username
            .clone()
            .unwrap_or_else(|| DEFAULT_USERNAME.to_string()),
        password,
    })
}

/// Error talking to the qBittorrent WebUI.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DownloadsError {
    /// Configured URL is not a plain HTTP URL.
    #[error("invalid qBittorrent URL")]
    InvalidUrl,
    /// Connection, timeout or HTTP transport failed.
    #[error("qBittorrent is unreachable")]
    Unreachable,
    /// Login was refused or the API rejected the session.
    #[error("qBittorrent rejected the login")]
    Unauthorized,
    /// WebUI returned a non-success status.
    #[error("qBittorrent returned an error status")]
    Status,
    /// Reply body was larger than allowed.
    #[error("qBittorrent reply was too large")]
    TooLarge,
    /// Reply was not the expected JSON.
    #[error("qBittorrent reply was not valid JSON")]
    InvalidJson,
}

fn error_text(error: DownloadsError) -> &'static str {
    match error {
        DownloadsError::InvalidUrl | DownloadsError::Unreachable | DownloadsError::Status => {
            "unavailable"
        }
        DownloadsError::Unauthorized => "unauthorized",
        DownloadsError::TooLarge => "too large",
        DownloadsError::InvalidJson => "invalid response",
    }
}

/// Parsed figures from one WebUI round trip.
#[derive(Clone, Debug, PartialEq)]
pub struct DownloadsSnapshot {
    /// Current total download speed in bytes per second.
    pub down_bps: u64,
    /// Current total upload speed in bytes per second.
    pub up_bps: u64,
    /// At most five active torrents, fastest first.
    pub active: Vec<ActiveDownload>,
}

impl DownloadsSnapshot {
    /// Converts the snapshot to the topic JSON value.
    pub fn into_value(self) -> Value {
        serde_json::to_value(DownloadsValue {
            configured: true,
            down_bps: self.down_bps,
            up_bps: self.up_bps,
            active: self.active,
            error: None,
        })
        .unwrap_or(Value::Null)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DownloadsValue {
    configured: bool,
    down_bps: u64,
    up_bps: u64,
    active: Vec<ActiveDownload>,
    error: Option<&'static str>,
}

fn error_value(configured: bool, error: &'static str) -> Value {
    serde_json::to_value(DownloadsValue {
        configured,
        down_bps: 0,
        up_bps: 0,
        active: Vec::new(),
        error: Some(error),
    })
    .unwrap_or(Value::Null)
}

/// One active torrent shown on the phone.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveDownload {
    /// Torrent name, bounded in length.
    pub name: String,
    /// Completion fraction, 0..1 rounded to three decimals.
    pub progress: f64,
    /// Current download speed in bytes per second.
    pub down_bps: u64,
    /// Remaining seconds, or None when qBittorrent does not know.
    pub eta_sec: Option<i64>,
    /// qBittorrent state text, trimmed.
    pub state: String,
}

/// Fetches transfer info and active torrents with the real 4 s / 1 MiB limits.
async fn fetch_downloads(
    url: &str,
    credentials: Option<&Credentials>,
) -> Result<DownloadsSnapshot, DownloadsError> {
    let base = normalize_base(url)?;
    let cookie = match credentials {
        Some(credentials) => Some(login(&base, credentials).await?),
        None => None,
    };
    let cookie_header = cookie.map(|cookie| format!("SID={cookie}"));
    let headers: Vec<(&str, &str)> = match &cookie_header {
        Some(value) => vec![("Cookie", value.as_str())],
        None => Vec::new(),
    };
    let transfer = get_json(&format!("{base}/api/v2/transfer/info"), &headers).await?;
    let torrents = get_json(
        &format!(
            "{base}/api/v2/torrents/info?filter=downloading&sort=dlspeed&reverse=true&limit=5"
        ),
        &headers,
    )
    .await?;
    parse_downloads(&transfer, &torrents)
}

fn normalize_base(url: &str) -> Result<String, DownloadsError> {
    let trimmed = url.trim().trim_end_matches('/');
    let uri: hyper::Uri = trimmed.parse().map_err(|_| DownloadsError::InvalidUrl)?;
    if uri.scheme_str() != Some("http") || uri.host().is_none() {
        return Err(DownloadsError::InvalidUrl);
    }
    Ok(trimmed.to_string())
}

async fn login(base: &str, credentials: &Credentials) -> Result<String, DownloadsError> {
    let body = format!(
        "username={}&password={}",
        form_encode(&credentials.username),
        form_encode(&credentials.password)
    );
    let headers = [
        ("Content-Type", "application/x-www-form-urlencoded"),
        ("Referer", base),
        ("Origin", base),
    ];
    let response = http_request(
        &format!("{base}/api/v2/auth/login"),
        "POST",
        &headers,
        body.into_bytes(),
    )
    .await?;
    if response.status == 403 {
        return Err(DownloadsError::Unauthorized);
    }
    if !(200..300).contains(&response.status) {
        return Err(DownloadsError::Status);
    }
    if String::from_utf8_lossy(&response.body).trim() != "Ok." {
        return Err(DownloadsError::Unauthorized);
    }
    session_cookie(&response.headers).ok_or(DownloadsError::Unauthorized)
}

async fn get_json(url: &str, headers: &[(&str, &str)]) -> Result<Vec<u8>, DownloadsError> {
    let response = http_request(url, "GET", headers, Vec::new()).await?;
    if response.status == 403 {
        return Err(DownloadsError::Unauthorized);
    }
    if !(200..300).contains(&response.status) {
        return Err(DownloadsError::Status);
    }
    Ok(response.body)
}

fn session_cookie(headers: &[(String, String)]) -> Option<String> {
    headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("set-cookie"))
        .find_map(|(_, value)| {
            let pair = value.split(';').next()?;
            let (name, cookie) = pair.split_once('=')?;
            let cookie = cookie.trim();
            if name.trim() == "SID" && !cookie.is_empty() {
                Some(cookie.to_string())
            } else {
                None
            }
        })
}

fn form_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(byte));
            }
            b' ' => out.push('+'),
            _ => {
                out.push('%');
                out.push(hex_digit(byte >> 4));
                out.push(hex_digit(byte & 0xf));
            }
        }
    }
    out
}

fn hex_digit(nibble: u8) -> char {
    match nibble {
        0..=9 => char::from(b'0' + nibble),
        _ => char::from(b'A' + (nibble - 10)),
    }
}

struct HttpResponse {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

async fn http_request(
    url: &str,
    method: &str,
    headers: &[(&str, &str)],
    body: Vec<u8>,
) -> Result<HttpResponse, DownloadsError> {
    match tokio::time::timeout(
        DOWNLOADS_REQUEST_TIMEOUT,
        http_request_inner(url, method, headers, body),
    )
    .await
    {
        Ok(result) => result,
        Err(_) => Err(DownloadsError::Unreachable),
    }
}

async fn http_request_inner(
    url: &str,
    method: &str,
    headers: &[(&str, &str)],
    body: Vec<u8>,
) -> Result<HttpResponse, DownloadsError> {
    let uri: hyper::Uri = url.parse().map_err(|_| DownloadsError::InvalidUrl)?;
    if uri.scheme_str() != Some("http") {
        return Err(DownloadsError::InvalidUrl);
    }
    let host = uri.host().ok_or(DownloadsError::InvalidUrl)?;
    let port = uri.port_u16().unwrap_or(80);
    let bracketed_host = if host.starts_with('[') || !host.contains(':') {
        host.to_string()
    } else {
        format!("[{host}]")
    };
    let host_header = match uri.port_u16() {
        Some(port) => format!("{bracketed_host}:{port}"),
        None => bracketed_host,
    };
    let connect_host = host.trim_start_matches('[').trim_end_matches(']');
    // The path alone: qBittorrent answers 404 to a full URL in the request line.
    let target: hyper::Uri = uri
        .path_and_query()
        .map_or("/", |path| path.as_str())
        .parse()
        .map_err(|_| DownloadsError::InvalidUrl)?;

    let stream = TcpStream::connect((connect_host, port))
        .await
        .map_err(|_| DownloadsError::Unreachable)?;
    let io = TokioIo::new(stream);
    let (mut sender, connection) = hyper::client::conn::http1::handshake(io)
        .await
        .map_err(|_| DownloadsError::Unreachable)?;
    let connection_task = tokio::spawn(async move {
        let _ = connection.await;
    });
    let result = async {
        let mut builder = Request::builder()
            .method(method)
            .uri(target)
            .header("Host", host_header)
            .header("Accept", "application/json");
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let request = builder
            .body(Full::new(Bytes::from(body)))
            .map_err(|_| DownloadsError::Unreachable)?;
        let response = sender
            .send_request(request)
            .await
            .map_err(|_| DownloadsError::Unreachable)?;
        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .filter_map(|(name, value)| {
                value
                    .to_str()
                    .ok()
                    .map(|value| (name.as_str().to_string(), value.to_string()))
            })
            .collect();
        if let Some(length) = response.headers().get("content-length")
            && let Ok(text) = length.to_str()
            && let Ok(value) = text.trim().parse::<usize>()
            && value > DOWNLOADS_MAX_REPLY_BYTES
        {
            return Err(DownloadsError::TooLarge);
        }
        let mut stream = response.into_body();
        let mut bytes = Vec::new();
        while let Some(frame) = stream.frame().await {
            let frame = frame.map_err(|_| DownloadsError::Unreachable)?;
            if let Some(data) = frame.data_ref() {
                if bytes.len().saturating_add(data.len()) > DOWNLOADS_MAX_REPLY_BYTES {
                    return Err(DownloadsError::TooLarge);
                }
                bytes.extend_from_slice(data);
            }
        }
        Ok(HttpResponse {
            status,
            headers,
            body: bytes,
        })
    }
    .await;
    connection_task.abort();
    result
}

/// Parses one transfer info reply into download and upload bytes per second.
pub fn parse_transfer(body: &[u8]) -> Result<(u64, u64), DownloadsError> {
    let value: Value = serde_json::from_slice(body).map_err(|_| DownloadsError::InvalidJson)?;
    let object = value.as_object().ok_or(DownloadsError::InvalidJson)?;
    Ok((
        speed(object.get("dl_info_speed")),
        speed(object.get("up_info_speed")),
    ))
}

/// Parses one torrent list reply into the bounded active list.
pub fn parse_torrents(body: &[u8]) -> Result<Vec<ActiveDownload>, DownloadsError> {
    let value: Value = serde_json::from_slice(body).map_err(|_| DownloadsError::InvalidJson)?;
    let array = value.as_array().ok_or(DownloadsError::InvalidJson)?;
    let mut active: Vec<ActiveDownload> = array
        .iter()
        .filter_map(torrent_reading)
        .filter(|torrent| torrent.progress < 1.0)
        .collect();
    active.sort_by_key(|torrent| std::cmp::Reverse(torrent.down_bps));
    active.truncate(MAX_ACTIVE);
    Ok(active)
}

/// Parses a transfer reply and a torrent list reply together.
pub fn parse_downloads(
    transfer: &[u8],
    torrents: &[u8],
) -> Result<DownloadsSnapshot, DownloadsError> {
    let (down_bps, up_bps) = parse_transfer(transfer)?;
    let active = parse_torrents(torrents)?;
    Ok(DownloadsSnapshot {
        down_bps,
        up_bps,
        active,
    })
}

fn torrent_reading(torrent: &Value) -> Option<ActiveDownload> {
    let object = torrent.as_object()?;
    let progress = object
        .get("progress")
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .clamp(0.0, 1.0);
    let eta = object
        .get("eta")
        .and_then(Value::as_i64)
        .unwrap_or(INFINITE_ETA_SEC);
    Some(ActiveDownload {
        name: truncate_chars(
            object.get("name").and_then(Value::as_str).unwrap_or(""),
            MAX_NAME_CHARS,
        ),
        progress: (progress * 1000.0).round() / 1000.0,
        down_bps: speed(object.get("dlspeed")),
        eta_sec: if (0..INFINITE_ETA_SEC).contains(&eta) {
            Some(eta)
        } else {
            None
        },
        state: truncate_chars(
            object
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim(),
            MAX_STATE_CHARS,
        ),
    })
}

fn speed(value: Option<&Value>) -> u64 {
    match value {
        Some(value) => value
            .as_u64()
            .or_else(|| value.as_i64().and_then(|v| u64::try_from(v).ok()))
            .or_else(|| value.as_f64().filter(|v| *v > 0.0).map(|v| v as u64))
            .unwrap_or(0),
        None => 0,
    }
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        text.chars().take(max).collect()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use serde_json::json;

    const TRANSFER: &str = r#"{
        "dl_info_speed": 1250000,
        "up_info_speed": 3400,
        "dl_info_data": 900000000,
        "up_info_data": 1000
    }"#;

    const TORRENTS: &str = r#"[
        {"name": "ubuntu.iso", "progress": 0.5, "dlspeed": 900000, "eta": 120, "state": "downloading"},
        {"name": "done.mkv", "progress": 1.0, "dlspeed": 500000, "eta": 0, "state": "uploading"},
        {"name": "slow.zip", "progress": 0.123456, "dlspeed": 1500000, "eta": 8640000, "state": "  stalledDL  "},
        {"name": "fast.mkv", "progress": 0.75, "dlspeed": 2000000, "eta": 60, "state": "downloading"},
        {"name": "b1", "progress": 0.1, "dlspeed": 10, "eta": 10, "state": "queuedDL"},
        {"name": "b2", "progress": 0.2, "dlspeed": 20, "eta": 20, "state": "queuedDL"},
        {"name": "b3", "progress": 0.3, "dlspeed": 30, "eta": 30, "state": "queuedDL"},
        {"name": "b4", "progress": 0.4, "dlspeed": 40, "eta": 40, "state": "queuedDL"}
    ]"#;

    #[test]
    fn module_metadata_is_downloads() {
        let module = DownloadsModule::new(DownloadsConfig::default()).unwrap();
        let info = module.info();
        assert_eq!(info.id.as_str(), "downloads");
        assert_eq!(info.topics.len(), 1);
        assert_eq!(info.topics[0].as_str(), "downloads");
        assert!(info.actions.is_empty());
    }

    #[test]
    fn transfer_speeds_are_parsed() {
        assert_eq!(
            parse_transfer(TRANSFER.as_bytes()).unwrap(),
            (1_250_000, 3400)
        );
        let missing = parse_transfer(b"{}").unwrap();
        assert_eq!(missing, (0, 0));
        let negative = parse_transfer(br#"{"dl_info_speed": -5, "up_info_speed": 12.9}"#).unwrap();
        assert_eq!(negative, (0, 12));
    }

    #[test]
    fn torrents_are_filtered_sorted_and_bounded() {
        let active = parse_torrents(TORRENTS.as_bytes()).unwrap();
        assert_eq!(active.len(), MAX_ACTIVE);
        let names: Vec<&str> = active.iter().map(|torrent| torrent.name.as_str()).collect();
        assert_eq!(names, ["fast.mkv", "slow.zip", "ubuntu.iso", "b4", "b3"]);
        assert!(active.iter().all(|torrent| torrent.name != "done.mkv"));
        let slow = &active[1];
        assert_eq!(slow.progress, 0.123);
        assert_eq!(slow.eta_sec, None);
        assert_eq!(slow.state, "stalledDL");
        assert_eq!(slow.down_bps, 1_500_000);
        let ubuntu = &active[2];
        assert_eq!(ubuntu.progress, 0.5);
        assert_eq!(ubuntu.eta_sec, Some(120));
        assert_eq!(ubuntu.state, "downloading");
    }

    #[test]
    fn torrent_defaults_and_bad_shapes() {
        let active = parse_torrents(br#"[{"name": "bare"}]"#).unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].progress, 0.0);
        assert_eq!(active[0].eta_sec, None);
        assert_eq!(active[0].state, "");
        assert_eq!(
            parse_torrents(b"not json").unwrap_err(),
            DownloadsError::InvalidJson
        );
        assert_eq!(
            parse_torrents(b"{}").unwrap_err(),
            DownloadsError::InvalidJson
        );
        assert_eq!(
            parse_transfer(b"[]").unwrap_err(),
            DownloadsError::InvalidJson
        );
    }

    #[test]
    fn snapshot_and_error_values_have_the_topic_shape() {
        let snapshot = parse_downloads(TRANSFER.as_bytes(), TORRENTS.as_bytes()).unwrap();
        let value = snapshot.into_value();
        assert_eq!(value["configured"], json!(true));
        assert_eq!(value["downBps"], json!(1_250_000));
        assert_eq!(value["upBps"], json!(3400));
        assert_eq!(value["error"], Value::Null);
        let active = value["active"].as_array().unwrap();
        assert_eq!(active.len(), MAX_ACTIVE);
        assert_eq!(active[0]["name"], json!("fast.mkv"));
        assert_eq!(active[0]["etaSec"], json!(60));
        assert_eq!(active[1]["etaSec"], Value::Null);

        let error = error_value(true, "unavailable");
        assert_eq!(error["configured"], json!(true));
        assert_eq!(error["error"], json!("unavailable"));
        assert_eq!(error["downBps"], json!(0));
        assert_eq!(error["active"], json!([]));
        assert_eq!(
            error_value(false, "unconfigured")["configured"],
            json!(false)
        );
    }

    #[test]
    fn session_cookie_is_read_from_set_cookie() {
        let headers = vec![
            ("Content-Type".to_string(), "text/plain".to_string()),
            (
                "Set-Cookie".to_string(),
                "SID=abc123; HttpOnly; path=/".to_string(),
            ),
        ];
        assert_eq!(session_cookie(&headers).as_deref(), Some("abc123"));
        assert_eq!(session_cookie(&[]), None);
        let empty = vec![("set-cookie".to_string(), "SID=; path=/".to_string())];
        assert_eq!(session_cookie(&empty), None);
    }

    #[test]
    fn form_encoding_escapes_reserved_bytes() {
        assert_eq!(form_encode("admin"), "admin");
        assert_eq!(form_encode("a b&c=d/é"), "a+b%26c%3Dd%2F%C3%A9");
    }

    #[test]
    fn base_url_requires_plain_http() {
        assert_eq!(
            normalize_base(" http://127.0.0.1:8080/ ").unwrap(),
            "http://127.0.0.1:8080"
        );
        assert_eq!(
            normalize_base("https://example.test").unwrap_err(),
            DownloadsError::InvalidUrl
        );
        assert_eq!(
            normalize_base("not a url").unwrap_err(),
            DownloadsError::InvalidUrl
        );
        assert_eq!(normalize_base("").unwrap_err(), DownloadsError::InvalidUrl);
    }

    #[test]
    fn error_texts_are_short() {
        for (error, text) in [
            (DownloadsError::InvalidUrl, "unavailable"),
            (DownloadsError::Unreachable, "unavailable"),
            (DownloadsError::Status, "unavailable"),
            (DownloadsError::Unauthorized, "unauthorized"),
            (DownloadsError::TooLarge, "too large"),
            (DownloadsError::InvalidJson, "invalid response"),
        ] {
            assert_eq!(error_text(error), text);
        }
    }

    #[test]
    fn speeds_accept_numbers_only() {
        let speed_of = |text: &str| {
            let value: Value = serde_json::from_str(text).unwrap();
            speed(Some(&value))
        };
        assert_eq!(speed_of("5"), 5);
        assert_eq!(speed_of("-5"), 0);
        assert_eq!(speed_of("5.9"), 5);
        assert_eq!(speed_of("-5.9"), 0);
        assert_eq!(speed_of("\"x\""), 0);
        assert_eq!(speed(None), 0);
    }

    #[test]
    fn names_and_states_are_truncated_by_characters() {
        assert_eq!(truncate_chars("abc", 3), "abc");
        assert_eq!(truncate_chars("ééé", 2), "éé");
        let active = parse_torrents(br#"[1, "x", {"name": "ok"}]"#).unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].name, "ok");
    }

    fn temp_file(name: &str) -> PathBuf {
        let mut random = [0u8; 8];
        getrandom::fill(&mut random).unwrap();
        let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        std::env::temp_dir().join(format!(
            "glance-downloads-{}-{suffix}-{name}",
            std::process::id()
        ))
    }

    #[tokio::test]
    async fn credentials_come_from_the_password_file() {
        let path = temp_file("password");
        let config = DownloadsConfig {
            url: "http://127.0.0.1:8080".to_string(),
            username: None,
            password_file: Some(path.clone()),
        };
        assert!(resolve_credentials(&config).await.is_none());
        std::fs::write(&path, "  secret \n").unwrap();
        let credentials = resolve_credentials(&config).await.unwrap();
        assert_eq!(credentials.username, DEFAULT_USERNAME);
        assert_eq!(credentials.password, "secret");
        let named = DownloadsConfig {
            username: Some("me".to_string()),
            ..config
        };
        assert_eq!(resolve_credentials(&named).await.unwrap().username, "me");
        std::fs::write(&path, "   ").unwrap();
        assert!(resolve_credentials(&named).await.is_none());
        std::fs::remove_file(&path).unwrap();
        assert!(
            resolve_credentials(&DownloadsConfig::default())
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn unconfigured_run_publishes_an_error() {
        let module = DownloadsModule::new(DownloadsConfig::default()).unwrap();
        let (hub, mut runtimes) = crate::module::Hub::new(vec![Box::new(module)]).unwrap();
        let topic = Topic::parse("downloads").unwrap();
        let (id, _) = hub.register_subscriber(std::slice::from_ref(&topic));
        let (module, ctx) = runtimes.pop().unwrap();
        let task = tokio::spawn(async move { module.run(ctx).await });
        let mut sent = std::collections::HashMap::new();
        let mut updates = Vec::new();
        for _ in 0..100 {
            updates = hub.pending_updates(
                std::slice::from_ref(&topic),
                &mut sent,
                true,
                tokio::time::Instant::now(),
            );
            if !updates.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].value["configured"], false);
        assert_eq!(updates[0].value["error"], "unconfigured");
        task.abort();
        hub.remove_subscriber(id);
    }

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn read_request(stream: &mut tokio::net::TcpStream) -> String {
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
        String::from_utf8(request).unwrap()
    }

    async fn serve_once(
        response: String,
    ) -> (std::net::SocketAddr, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let request = read_request(&mut stream).await;
            stream.write_all(response.as_bytes()).await.unwrap();
            request
        });
        (addr, task)
    }

    fn response(body: &str, extra_headers: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}{extra_headers}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    #[tokio::test]
    async fn fetch_reads_transfer_and_torrents_from_a_local_webui() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let request = read_request(&mut stream).await;
                assert!(request.starts_with("GET /api/v2/"), "{request}");
                let body = if request.contains("/api/v2/transfer/info") {
                    r#"{"dl_info_speed": 10, "up_info_speed": 2}"#
                } else {
                    r#"[{"name":"t","progress":0.5,"dlspeed":5,"eta":3,"state":"downloading"}]"#
                };
                stream
                    .write_all(response(body, "").as_bytes())
                    .await
                    .unwrap();
            }
        });
        let snapshot = fetch_downloads(&format!("http://{addr}"), None)
            .await
            .unwrap();
        assert_eq!(snapshot.down_bps, 10);
        assert_eq!(snapshot.up_bps, 2);
        assert_eq!(snapshot.active[0].name, "t");
        task.await.unwrap();
    }

    #[tokio::test]
    async fn login_posts_credentials_and_reads_the_cookie() {
        let (addr, task) = serve_once(response("Ok.", "\r\nSet-Cookie: SID=abc; HttpOnly")).await;
        let credentials = Credentials {
            username: "admin".to_string(),
            password: "p w".to_string(),
        };
        let cookie = login(&format!("http://{addr}"), &credentials)
            .await
            .unwrap();
        assert_eq!(cookie, "abc");
        let request = task.await.unwrap();
        assert!(
            request.starts_with("POST /api/v2/auth/login HTTP/1.1"),
            "{request}"
        );
        assert!(request.contains("username=admin&password=p+w"));
    }

    #[tokio::test]
    async fn login_failures_map_to_errors() {
        let (addr, _task) = serve_once(
            "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
        )
        .await;
        let credentials = Credentials {
            username: "admin".to_string(),
            password: "x".to_string(),
        };
        assert_eq!(
            login(&format!("http://{addr}"), &credentials)
                .await
                .unwrap_err(),
            DownloadsError::Unauthorized
        );

        let (addr, _task) = serve_once(response("Fails.", "")).await;
        assert_eq!(
            login(&format!("http://{addr}"), &credentials)
                .await
                .unwrap_err(),
            DownloadsError::Unauthorized
        );

        let (addr, _task) = serve_once(
            "HTTP/1.1 500 Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                .to_string(),
        )
        .await;
        assert_eq!(
            login(&format!("http://{addr}"), &credentials)
                .await
                .unwrap_err(),
            DownloadsError::Status
        );
    }

    #[tokio::test]
    async fn get_json_reports_status_errors() {
        let (addr, _task) = serve_once(
            "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
        )
        .await;
        assert_eq!(
            get_json(&format!("http://{addr}/x"), &[])
                .await
                .unwrap_err(),
            DownloadsError::Unauthorized
        );
        let (addr, _task) = serve_once(
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
        )
        .await;
        assert_eq!(
            get_json(&format!("http://{addr}/x"), &[])
                .await
                .unwrap_err(),
            DownloadsError::Status
        );
        assert_eq!(
            get_json("ftp://127.0.0.1/x", &[]).await.unwrap_err(),
            DownloadsError::InvalidUrl
        );
    }
}
