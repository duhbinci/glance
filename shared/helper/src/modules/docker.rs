//! Docker container summary read from a read-only socket proxy.
//!
//! The proxy speaks plain HTTP/1.1. `hyper` with `hyper-util` was chosen as a small
//! existing HTTP/1 client in the workspace graph: it gives a streaming response body
//! that can be bounded byte by byte, without adding a full URL or HTTP stack.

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

const DOCKER_TOPIC: &str = "docker";
const DOCKER_INTERVAL: Duration = Duration::from_secs(10);
const DOCKER_TTL: Duration = Duration::from_secs(30);
/// Whole request limit.
pub const DOCKER_REQUEST_TIMEOUT: Duration = Duration::from_secs(4);
/// Maximum reply body accepted from the proxy.
pub const DOCKER_MAX_REPLY_BYTES: usize = 4 * 1024 * 1024;
const MAX_CONTAINERS: usize = 64;
const MAX_NAME_CHARS: usize = 256;
const MAX_STATE_CHARS: usize = 64;

/// Configuration for the Docker module.
#[derive(Clone, Debug)]
pub struct DockerConfig {
    /// HTTP address of the read-only Docker socket proxy, such as `http://127.0.0.1:2375`.
    pub url: String,
}

/// Linux Docker module.
pub struct DockerModule {
    config: DockerConfig,
    info: ModuleInfo,
    topic: Topic,
}

impl DockerModule {
    /// Creates a Docker module from config.
    pub fn new(config: DockerConfig) -> Result<Self, &'static str> {
        let id = Ident::parse("docker").map_err(|_| "invalid docker module id")?;
        let topic = Topic::parse(DOCKER_TOPIC).map_err(|_| "invalid docker topic")?;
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

impl Module for DockerModule {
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
            let mut last_ok: Option<bool> = None;
            loop {
                ctx.wanted(&topic).await;
                while ctx.is_wanted(&topic) {
                    match fetch_containers(&config.url).await {
                        Ok(snapshot) => {
                            if last_ok != Some(true) {
                                tracing::info!(module = "docker", "docker proxy reachable");
                                last_ok = Some(true);
                            }
                            let value = snapshot.into_value();
                            ctx.publish(&topic, value, DOCKER_TTL);
                        }
                        Err(error) => {
                            if last_ok != Some(false) {
                                tracing::warn!(module = "docker", error = %error, "docker proxy unavailable");
                                last_ok = Some(false);
                            }
                        }
                    }
                    tokio::time::sleep(DOCKER_INTERVAL).await;
                }
            }
        })
    }
}

/// Error reading the Docker proxy.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DockerError {
    /// Bad configured URL.
    #[error("invalid docker proxy URL")]
    InvalidUrl,
    /// Connection or HTTP transport failed.
    #[error("docker proxy unreachable")]
    Unreachable,
    /// Proxy returned a non-success status.
    #[error("docker proxy returned an error status")]
    Status,
    /// Reply body was larger than allowed.
    #[error("docker proxy reply was too large")]
    TooLarge,
    /// Reply was not valid expected JSON.
    #[error("docker proxy reply was not valid JSON")]
    InvalidJson,
}

/// Parsed container summary from the proxy.
#[derive(Debug)]
pub struct DockerSnapshot {
    /// Number of containers whose state is `running`.
    pub running: u64,
    /// Total containers reported before truncation.
    pub total: u64,
    /// At most 64 containers, problems first then by name.
    pub containers: Vec<ContainerReading>,
    /// True when more than 64 containers existed.
    pub truncated: bool,
}

impl DockerSnapshot {
    /// Converts the snapshot to the topic JSON value.
    pub fn into_value(self) -> Value {
        serde_json::to_value(DockerValue {
            running: self.running,
            total: self.total,
            containers: self.containers,
            truncated: self.truncated,
        })
        .unwrap_or(Value::Null)
    }
}

#[derive(Serialize)]
struct DockerValue {
    running: u64,
    total: u64,
    containers: Vec<ContainerReading>,
    truncated: bool,
}

/// One container summary.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct ContainerReading {
    /// Container name without the leading slash.
    pub name: String,
    /// Container state such as `running` or `exited`.
    pub state: String,
    /// Health text parsed from status, or None.
    pub health: Option<String>,
}

impl ContainerReading {
    fn is_bad(&self) -> bool {
        self.state != "running" || self.health.as_deref() == Some("unhealthy")
    }
}

/// Fetches the container list with the real 4 s / 4 MiB limits.
pub async fn fetch_containers(url: &str) -> Result<DockerSnapshot, DockerError> {
    let body = fetch_body(url, DOCKER_REQUEST_TIMEOUT, DOCKER_MAX_REPLY_BYTES).await?;
    parse_containers(&body)
}

async fn fetch_body(url: &str, limit: Duration, max_bytes: usize) -> Result<Vec<u8>, DockerError> {
    match tokio::time::timeout(limit, fetch_body_inner(url, max_bytes)).await {
        Ok(result) => result,
        Err(_) => Err(DockerError::Unreachable),
    }
}

async fn fetch_body_inner(url: &str, max_bytes: usize) -> Result<Vec<u8>, DockerError> {
    let base: hyper::Uri = url.parse().map_err(|_| DockerError::InvalidUrl)?;
    if base.scheme_str() != Some("http") {
        return Err(DockerError::InvalidUrl);
    }
    let host = base.host().ok_or(DockerError::InvalidUrl)?;
    let port = base.port_u16().unwrap_or(80);
    let base_text = url.trim_end_matches('/');
    let request_uri: hyper::Uri = format!("{base_text}/containers/json?all=1")
        .parse()
        .map_err(|_| DockerError::InvalidUrl)?;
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
        .map_err(|_| DockerError::Unreachable)?;
    let io = TokioIo::new(stream);
    let (mut sender, connection) = hyper::client::conn::http1::handshake(io)
        .await
        .map_err(|_| DockerError::Unreachable)?;
    let connection_task = tokio::spawn(async move {
        let _ = connection.await;
    });
    let result = async {
        let request = Request::builder()
            .method("GET")
            .uri(request_uri)
            .header("Host", host_header)
            .header("Accept", "application/json")
            .body(Full::new(Bytes::new()))
            .map_err(|_| DockerError::Unreachable)?;
        let response = sender
            .send_request(request)
            .await
            .map_err(|_| DockerError::Unreachable)?;
        if !response.status().is_success() {
            return Err(DockerError::Status);
        }
        if let Some(length) = response.headers().get("content-length")
            && let Ok(text) = length.to_str()
            && let Ok(value) = text.trim().parse::<usize>()
            && value > max_bytes
        {
            return Err(DockerError::TooLarge);
        }
        let mut body = response.into_body();
        let mut bytes = Vec::new();
        while let Some(frame) = body.frame().await {
            let frame = frame.map_err(|_| DockerError::Unreachable)?;
            if let Some(data) = frame.data_ref() {
                if bytes.len().saturating_add(data.len()) > max_bytes {
                    return Err(DockerError::TooLarge);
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

/// Parses a Docker `/containers/json` reply into the bounded summary.
pub fn parse_containers(body: &[u8]) -> Result<DockerSnapshot, DockerError> {
    let value: Value = serde_json::from_slice(body).map_err(|_| DockerError::InvalidJson)?;
    let array = value.as_array().ok_or(DockerError::InvalidJson)?;
    let total = array.len() as u64;
    let mut containers = Vec::new();
    let mut running = 0u64;
    for item in array {
        let object = item.as_object().ok_or(DockerError::InvalidJson)?;
        let state = object
            .get("State")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        if state == "running" {
            running += 1;
        }
        let name = container_name(object);
        let status = object.get("Status").and_then(Value::as_str).unwrap_or("");
        let health = parse_health(status);
        containers.push(ContainerReading {
            name,
            state: truncate_chars(state, MAX_STATE_CHARS),
            health,
        });
    }
    let truncated = containers.len() > MAX_CONTAINERS;
    containers.sort_by(|a, b| {
        let a_bad = a.is_bad();
        let b_bad = b.is_bad();
        b_bad.cmp(&a_bad).then_with(|| a.name.cmp(&b.name))
    });
    containers.truncate(MAX_CONTAINERS);
    Ok(DockerSnapshot {
        running,
        total,
        containers,
        truncated,
    })
}

fn container_name(object: &serde_json::Map<String, Value>) -> String {
    let from_names = object
        .get("Names")
        .and_then(Value::as_array)
        .and_then(|names| names.first())
        .and_then(Value::as_str)
        .map(|name| name.trim_start_matches('/').to_string());
    let from_id = object
        .get("Id")
        .and_then(Value::as_str)
        .map(|id| id.chars().take(12).collect::<String>());
    let name = from_names
        .filter(|name| !name.is_empty())
        .or(from_id)
        .unwrap_or_default();
    truncate_chars(&name, MAX_NAME_CHARS)
}

fn parse_health(status: &str) -> Option<String> {
    if status.contains("(unhealthy)") {
        Some("unhealthy".to_string())
    } else if status.contains("(healthy)") {
        Some("healthy".to_string())
    } else if status.contains("(health: starting)") {
        Some("starting".to_string())
    } else {
        None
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
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_fake_http(
        response: Vec<u8>,
        delay: Option<Duration>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let url = format!("http://{addr}");
        let task = tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut request = Vec::new();
                let mut buf = [0u8; 512];
                while let Ok(read) = stream.read(&mut buf).await {
                    if read == 0 {
                        break;
                    }
                    request.extend_from_slice(&buf[..read]);
                    if request.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                if let Some(delay) = delay {
                    tokio::time::sleep(delay).await;
                }
                let _ = stream.write_all(&response).await;
                let _ = stream.shutdown().await;
            }
        });
        (url, task)
    }

    fn response(body: &[u8], include_length: bool) -> Vec<u8> {
        let mut out = if include_length {
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .into_bytes()
        } else {
            b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n"
                .to_vec()
        };
        out.extend_from_slice(body);
        out
    }

    #[tokio::test]
    async fn fake_server_order_health_and_truncation() {
        let mut containers: Vec<Value> = Vec::new();
        containers.push(serde_json::json!({
            "Names": ["/m-unhealthy"],
            "State": "running",
            "Status": "Up 1 hour (unhealthy)"
        }));
        containers.push(serde_json::json!({
            "Names": ["/z-exited"],
            "State": "exited",
            "Status": "Exited (0) 2 hours ago"
        }));
        containers.push(serde_json::json!({
            "Names": ["/a-healthy"],
            "State": "running",
            "Status": "Up 3 hours (healthy)"
        }));
        containers.push(serde_json::json!({
            "Names": ["/b-starting"],
            "State": "running",
            "Status": "Up 1 minute (health: starting)"
        }));
        containers.push(serde_json::json!({
            "Names": ["/c-plain"],
            "State": "running",
            "Status": "Up 2 minutes"
        }));
        for i in 0..61 {
            containers.push(serde_json::json!({
                "Names": [format!("/fill-{i:02}")],
                "State": "running",
                "Status": "Up 5 minutes (healthy)"
            }));
        }
        let total = containers.len();
        assert_eq!(total, 66);
        let body = serde_json::to_vec(&Value::Array(containers)).unwrap();
        let (url, task) = spawn_fake_http(response(&body, true), None).await;
        let snapshot = fetch_containers(&url).await.unwrap();
        task.abort();
        assert!(snapshot.truncated);
        assert_eq!(snapshot.total, total as u64);
        assert_eq!(snapshot.running, 65);
        assert_eq!(snapshot.containers.len(), 64);
        assert_eq!(snapshot.containers[0].name, "m-unhealthy");
        assert_eq!(snapshot.containers[0].health.as_deref(), Some("unhealthy"));
        assert_eq!(snapshot.containers[1].name, "z-exited");
        assert_eq!(snapshot.containers[1].health, None);
        let healthy = snapshot
            .containers
            .iter()
            .find(|c| c.name == "a-healthy")
            .unwrap();
        assert_eq!(healthy.health.as_deref(), Some("healthy"));
        let starting = snapshot
            .containers
            .iter()
            .find(|c| c.name == "b-starting")
            .unwrap();
        assert_eq!(starting.health.as_deref(), Some("starting"));
        let plain = snapshot
            .containers
            .iter()
            .find(|c| c.name == "c-plain")
            .unwrap();
        assert_eq!(plain.health, None);
    }

    #[tokio::test]
    async fn oversized_reply_rejected() {
        let body = vec![b' '; 4096];
        let (url, task) = spawn_fake_http(response(&body, true), None).await;
        let result = fetch_body(&url, Duration::from_secs(1), 1024).await;
        task.abort();
        assert_eq!(result.unwrap_err(), DockerError::TooLarge);

        let (url, task) = spawn_fake_http(response(&body, false), None).await;
        let result = fetch_body(&url, Duration::from_secs(1), 1024).await;
        task.abort();
        assert_eq!(result.unwrap_err(), DockerError::TooLarge);
    }

    #[tokio::test]
    async fn timeout_and_unreachable() {
        let (url, task) =
            spawn_fake_http(response(b"[]", true), Some(Duration::from_millis(300))).await;
        let result = fetch_body(&url, Duration::from_millis(40), 1024).await;
        task.abort();
        assert_eq!(result.unwrap_err(), DockerError::Unreachable);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let url = format!("http://{addr}");
        let result = fetch_body(&url, Duration::from_secs(1), 1024).await;
        assert_eq!(result.unwrap_err(), DockerError::Unreachable);
    }

    #[tokio::test]
    async fn not_json_and_bad_shape() {
        let (url, task) = spawn_fake_http(response(b"<html>not json", true), None).await;
        let result = fetch_containers(&url).await;
        task.abort();
        assert_eq!(result.unwrap_err(), DockerError::InvalidJson);
        assert_eq!(
            parse_containers(br#"{"not":"array"}"#).unwrap_err(),
            DockerError::InvalidJson
        );
        assert_eq!(
            parse_containers(br#"[{"Names":["/a"],"State":"exited","Status":""}]"#)
                .unwrap()
                .containers[0]
                .name,
            "a"
        );
    }

    #[test]
    fn health_text_parsing() {
        assert_eq!(
            parse_health("Up 2 hours (healthy)").as_deref(),
            Some("healthy")
        );
        assert_eq!(
            parse_health("Up 2 hours (unhealthy)").as_deref(),
            Some("unhealthy")
        );
        assert_eq!(
            parse_health("Up 2 seconds (health: starting)").as_deref(),
            Some("starting")
        );
        assert_eq!(parse_health("Up 2 hours"), None);
    }
}
