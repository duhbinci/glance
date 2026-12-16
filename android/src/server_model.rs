//! Server page model and Home alerts from helper `system` and `docker` topics.
//!
//! All values carry their age and lifetime. A value from a disconnected helper
//! is never shown as live: it becomes old or missing, and Home alerts.

use std::time::{Duration, Instant};

use serde_json::Value;

/// Disk usage fraction that raises an alert on Home.
pub const DISK_ALERT_FRACTION: f64 = 0.9;
/// Maximum container rows shown on the Server page.
pub const MAX_CONTAINER_ROWS: usize = 6;

/// Freshness of one topic value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Freshness {
    /// Within the helper-provided lifetime and the helper is connected.
    Fresh,
    /// Past its lifetime, or kept from a disconnected helper.
    Stale,
    /// No value has arrived yet.
    Missing,
}

/// One container shown on the Docker part of the Server page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContainerRow {
    /// Container name.
    pub name: String,
    /// Docker state text such as `running` or `exited`.
    pub state: String,
    /// Health text when the container defines one.
    pub health: Option<String>,
    /// True when the container is not running or is unhealthy.
    pub bad: bool,
}

impl ContainerRow {
    /// Short status line for the container row.
    pub fn status_text(&self) -> String {
        match &self.health {
            Some(health) if !health.is_empty() => format!("{} · {}", self.state, health),
            _ => self.state.clone(),
        }
    }
}

/// Parsed `system` topic.
#[derive(Clone, Debug, Default)]
pub struct SystemData {
    /// Hostname reported by the helper.
    pub host: Option<String>,
    /// Uptime in seconds.
    pub uptime_sec: Option<f64>,
    /// One-minute load average.
    pub load1: Option<f64>,
    /// CPU usage percentage.
    pub cpu_percent: Option<f64>,
    /// Memory used bytes.
    pub memory_used: Option<u64>,
    /// Memory total bytes.
    pub memory_total: Option<u64>,
    /// CPU temperature in Celsius.
    pub temperature_c: Option<f64>,
    /// Network interface name.
    pub network_interface: Option<String>,
    /// Download bytes per second.
    pub down_bps: Option<u64>,
    /// Upload bytes per second.
    pub up_bps: Option<u64>,
    /// Configured disks.
    pub disks: Vec<DiskData>,
}

/// One disk from the `system` topic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiskData {
    /// Configured label or mount name.
    pub label: String,
    /// Used bytes, if readable.
    pub used_bytes: Option<u64>,
    /// Total bytes, if readable.
    pub total_bytes: Option<u64>,
}

impl DiskData {
    /// Used fraction from 0.0 to 1.0 when both numbers are usable.
    pub fn fraction(&self) -> Option<f64> {
        let total = self.total_bytes?;
        if total == 0 {
            return None;
        }
        let used = self.used_bytes?;
        Some((used as f64 / total as f64).clamp(0.0, 1.0))
    }
}

/// Parsed `docker` topic.
#[derive(Clone, Debug, Default)]
pub struct DockerData {
    /// Running containers.
    pub running: u64,
    /// All containers.
    pub total: u64,
    /// Container summaries, bounded by the parser.
    pub containers: Vec<ContainerRow>,
    /// True when the helper truncated a longer list.
    pub truncated: bool,
}

#[derive(Clone, Debug)]
struct TopicEntry<T> {
    data: T,
    age_ms: u64,
    ttl_ms: u64,
    received_at: Instant,
}

impl<T> TopicEntry<T> {
    fn freshness(&self, now: Instant, connected: bool) -> Freshness {
        if !connected {
            return Freshness::Stale;
        }
        let elapsed_ms = now.saturating_duration_since(self.received_at).as_millis();
        let total_age = u128::from(self.age_ms).saturating_add(elapsed_ms);
        if total_age < u128::from(self.ttl_ms) {
            Freshness::Fresh
        } else {
            Freshness::Stale
        }
    }
}

/// Latest `system` and `docker` values from one helper.
#[derive(Clone, Debug, Default)]
pub struct ServerData {
    system: Option<TopicEntry<SystemData>>,
    docker: Option<TopicEntry<DockerData>>,
}

impl ServerData {
    /// Applies one topic update. Returns false for topics the Server page ignores.
    pub fn apply_update(
        &mut self,
        topic: &str,
        value: &Value,
        age_ms: u64,
        ttl_ms: u64,
        received_at: Instant,
    ) -> bool {
        match topic {
            "system" => {
                self.system = Some(TopicEntry {
                    data: parse_system(value),
                    age_ms,
                    ttl_ms,
                    received_at,
                });
                true
            }
            "docker" => {
                self.docker = Some(TopicEntry {
                    data: parse_docker(value),
                    age_ms,
                    ttl_ms,
                    received_at,
                });
                true
            }
            _ => false,
        }
    }

    /// Freshness of the system topic.
    pub fn system_freshness(&self, now: Instant, connected: bool) -> Freshness {
        self.system
            .as_ref()
            .map_or(Freshness::Missing, |entry| entry.freshness(now, connected))
    }

    /// Freshness of the docker topic.
    pub fn docker_freshness(&self, now: Instant, connected: bool) -> Freshness {
        self.docker
            .as_ref()
            .map_or(Freshness::Missing, |entry| entry.freshness(now, connected))
    }

    /// Parsed system figures when available.
    pub fn system(&self) -> Option<&SystemData> {
        self.system.as_ref().map(|entry| &entry.data)
    }

    /// Parsed Docker figures when available.
    pub fn docker(&self) -> Option<&DockerData> {
        self.docker.as_ref().map(|entry| &entry.data)
    }
}

fn parse_system(value: &Value) -> SystemData {
    let Some(object) = value.as_object() else {
        return SystemData::default();
    };
    let host = object
        .get("host")
        .and_then(Value::as_str)
        .map(|text| text.chars().take(64).collect());
    let memory = object.get("memory");
    let network = object.get("network");
    let disks = object
        .get("disks")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .take(8)
                .filter_map(|item| {
                    let map = item.as_object()?;
                    let label = map
                        .get("label")
                        .and_then(Value::as_str)
                        .unwrap_or("disk")
                        .chars()
                        .take(32)
                        .collect();
                    Some(DiskData {
                        label,
                        used_bytes: map.get("usedBytes").and_then(Value::as_u64),
                        total_bytes: map.get("totalBytes").and_then(Value::as_u64),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    SystemData {
        host,
        uptime_sec: object.get("uptimeSec").and_then(Value::as_f64),
        load1: object.get("load1").and_then(Value::as_f64),
        cpu_percent: object.get("cpuPercent").and_then(Value::as_f64),
        memory_used: memory
            .and_then(|m| m.get("usedBytes"))
            .and_then(Value::as_u64),
        memory_total: memory
            .and_then(|m| m.get("totalBytes"))
            .and_then(Value::as_u64),
        temperature_c: object.get("temperatureC").and_then(Value::as_f64),
        network_interface: network
            .and_then(|n| n.get("interface"))
            .and_then(Value::as_str)
            .map(|text| text.chars().take(32).collect()),
        down_bps: network
            .and_then(|n| n.get("downBytesPerSec"))
            .and_then(Value::as_u64),
        up_bps: network
            .and_then(|n| n.get("upBytesPerSec"))
            .and_then(Value::as_u64),
        disks,
    }
}

fn parse_docker(value: &Value) -> DockerData {
    let Some(object) = value.as_object() else {
        return DockerData::default();
    };
    let containers = object
        .get("containers")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .take(64)
                .filter_map(|item| {
                    let map = item.as_object()?;
                    let name: String = map
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("container")
                        .chars()
                        .take(64)
                        .collect();
                    let state: String = map
                        .get("state")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown")
                        .chars()
                        .take(32)
                        .collect();
                    let health = map
                        .get("health")
                        .and_then(Value::as_str)
                        .map(|text| text.chars().take(32).collect::<String>());
                    let bad = state != "running" || health.as_deref() == Some("unhealthy");
                    Some(ContainerRow {
                        name,
                        state,
                        health,
                        bad,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    DockerData {
        running: object.get("running").and_then(Value::as_u64).unwrap_or(0),
        total: object.get("total").and_then(Value::as_u64).unwrap_or(0),
        containers,
        truncated: object
            .get("truncated")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    }
}

/// Readiness of one helper connection as shown in the Server page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectionState {
    /// Signed in and receiving updates.
    Connected {
        /// Helper protocol version.
        protocol: u16,
        /// Helper build version.
        version: String,
        /// Module ids announced in welcome.
        modules: Vec<String>,
    },
    /// Trying or waiting to reconnect.
    Offline {
        /// Short explanation.
        message: String,
    },
    /// The pinned certificate changed; pairing again is required.
    CertificateChanged,
    /// The helper refused the credential (revoked).
    Revoked,
    /// Metadata exists but the credential is missing from the secret store.
    CredentialMissing,
}

impl ConnectionState {
    /// True when a signed-in connection is active.
    pub fn is_connected(&self) -> bool {
        matches!(self, Self::Connected { .. })
    }

    /// Short status text for the helper list and Server page.
    pub fn status_text(&self) -> String {
        match self {
            Self::Connected { version, .. } => {
                if version.is_empty() {
                    "Connected".to_owned()
                } else {
                    format!("Connected · v{version}")
                }
            }
            Self::Offline { message } => message.clone(),
            Self::CertificateChanged => "Certificate changed — pair again".to_owned(),
            Self::Revoked => "Revoked — pair again".to_owned(),
            Self::CredentialMissing => "Credential missing — pair again".to_owned(),
        }
    }

    /// Module ids announced by a connected helper.
    pub fn modules(&self) -> &[String] {
        match self {
            Self::Connected { modules, .. } => modules,
            _ => &[],
        }
    }
}

/// Input needed to build the Server page view for the selected helper.
pub struct ServerViewInput<'a> {
    /// Selected helper name, or none when no helper is paired.
    pub name: Option<&'a str>,
    /// Selected helper index, zero-based.
    pub index: usize,
    /// Number of paired helpers.
    pub count: usize,
    /// Selected helper connection state.
    pub connection: Option<&'a ConnectionState>,
    /// Selected helper topic data.
    pub data: &'a ServerData,
    /// Current local time for freshness checks.
    pub now: Instant,
}

/// Slint-ready Server page values.
#[derive(Clone, Debug, PartialEq)]
pub struct ServerView {
    /// Selected helper name or `No helper`.
    pub helper_name: String,
    /// Header host label.
    pub host: String,
    /// Picker position text.
    pub picker: String,
    /// Connection/freshness status line.
    pub status: String,
    /// True when live figures are present.
    pub live: bool,
    /// Download rate text.
    pub download: String,
    /// Upload rate text.
    pub upload: String,
    /// CPU percentage text.
    pub cpu: String,
    /// CPU bar fraction 0..1.
    pub cpu_bar: f32,
    /// Memory text.
    pub memory: String,
    /// Memory bar fraction 0..1.
    pub memory_bar: f32,
    /// Disk text with label.
    pub disk: String,
    /// Disk bar fraction 0..1.
    pub disk_bar: f32,
    /// Temperature text.
    pub temperature: String,
    /// Temperature bar fraction 0..1.
    pub temperature_bar: f32,
    /// Empty-state or waiting text for system figures.
    pub system_placeholder: String,
    /// Running/total container summary.
    pub containers_summary: String,
    /// Docker placeholder shown when no container data is available.
    pub docker_placeholder: String,
    /// Container rows.
    pub container_rows: Vec<ContainerRow>,
    /// Footer line with Up/Containers/Load.
    pub footer: String,
    /// True when a helper is paired and selected.
    pub has_helper: bool,
}

/// Shows the standalone placeholder when no helper is paired.
pub fn placeholder_server_view() -> ServerView {
    ServerView {
        helper_name: "No helper".to_owned(),
        host: "No helper paired".to_owned(),
        picker: "No servers".to_owned(),
        status: "Standalone".to_owned(),
        live: false,
        download: "–".to_owned(),
        upload: "–".to_owned(),
        cpu: "–".to_owned(),
        cpu_bar: 0.0,
        memory: "–".to_owned(),
        memory_bar: 0.0,
        disk: "–".to_owned(),
        disk_bar: 0.0,
        temperature: "–".to_owned(),
        temperature_bar: 0.0,
        system_placeholder: "Pair a helper to see server figures".to_owned(),
        containers_summary: "–".to_owned(),
        docker_placeholder: "Docker status needs a paired helper".to_owned(),
        container_rows: Vec::new(),
        footer: "Up –  ·  Containers –  ·  Load –".to_owned(),
        has_helper: false,
    }
}

/// Builds the Server page values from the selected helper.
pub fn server_view(input: ServerViewInput<'_>) -> ServerView {
    let Some(name) = input.name else {
        return placeholder_server_view();
    };
    let connection = input.connection;
    let connected = connection.is_some_and(ConnectionState::is_connected);
    let modules = connection.map(ConnectionState::modules).unwrap_or(&[]);
    let system_freshness = input.data.system_freshness(input.now, connected);
    let docker_freshness = input.data.docker_freshness(input.now, connected);
    let system = input.data.system();
    let docker = input.data.docker();

    let picker = if input.count > 1 {
        format!("{} / {} · {}", input.index + 1, input.count, name)
    } else {
        name.to_owned()
    };
    let status = match (connected, system_freshness) {
        (false, _) => {
            connection.map_or_else(|| "Not connected".to_owned(), ConnectionState::status_text)
        }
        (true, Freshness::Fresh) => "Live".to_owned(),
        (true, Freshness::Stale) => "Old figures".to_owned(),
        (true, Freshness::Missing) => "Waiting for figures".to_owned(),
    };
    let host = system
        .and_then(|data| data.host.clone())
        .filter(|host| !host.is_empty())
        .unwrap_or_else(|| format!("Server · {name}"));

    let system_placeholder = if system.is_some() {
        String::new()
    } else if !modules.iter().any(|module| module == "system") {
        if connected {
            "This helper does not offer system figures".to_owned()
        } else {
            "Waiting for a helper connection".to_owned()
        }
    } else if connected {
        "Waiting for system figures…".to_owned()
    } else {
        "Pair a helper to see server figures".to_owned()
    };

    let (cpu_text, cpu_bar) = match system.and_then(|data| data.cpu_percent) {
        Some(value) => (
            format!("{:.0}%", value.clamp(0.0, 100.0)),
            fraction(value / 100.0),
        ),
        None => ("–".to_owned(), 0.0),
    };
    let memory_fraction = system.and_then(|data| {
        let total = data.memory_total?;
        if total == 0 {
            return None;
        }
        Some((data.memory_used.unwrap_or(0) as f64 / total as f64).clamp(0.0, 1.0))
    });
    let memory_text = match memory_fraction {
        Some(value) => format!("{:.0}%", value * 100.0),
        None => "–".to_owned(),
    };
    let (disk_text, disk_bar) = match system.and_then(worst_disk) {
        Some((disk, fraction)) => (
            format!("{:.0}% · {}", fraction * 100.0, disk.label),
            fraction as f32,
        ),
        None => ("–".to_owned(), 0.0),
    };
    let (temperature_text, temperature_bar) = match system.and_then(|data| data.temperature_c) {
        Some(value) => (format!("{:.0}°C", value), fraction(value / 100.0)),
        None => ("–".to_owned(), 0.0),
    };
    let download = format_rate(system.and_then(|data| data.down_bps));
    let upload = format_rate(system.and_then(|data| data.up_bps));

    let docker_placeholder = if docker_freshness == Freshness::Missing {
        if connected {
            if modules.iter().any(|module| module == "docker") {
                "Waiting for Docker status…".to_owned()
            } else {
                "Docker module is not available on this helper".to_owned()
            }
        } else {
            "Docker status needs a helper connection".to_owned()
        }
    } else {
        String::new()
    };
    let (containers_summary, container_rows) = match docker {
        Some(data) => (
            if data.total == 0 {
                "No containers".to_owned()
            } else {
                format!("{} / {} running", data.running, data.total)
            },
            data.containers
                .iter()
                .take(MAX_CONTAINER_ROWS)
                .cloned()
                .collect::<Vec<_>>(),
        ),
        None => ("–".to_owned(), Vec::new()),
    };
    let footer = format!(
        "Up {}  ·  Containers {}  ·  Load {}",
        format_uptime(system.and_then(|data| data.uptime_sec)),
        match docker {
            Some(data) => format!("{}/{}", data.running, data.total),
            None => "–".to_owned(),
        },
        system
            .and_then(|data| data.load1)
            .map_or_else(|| "–".to_owned(), |value| format!("{value:.2}"))
    );

    ServerView {
        helper_name: name.to_owned(),
        host,
        picker,
        status,
        live: connected && system_freshness == Freshness::Fresh,
        download,
        upload,
        cpu: cpu_text,
        cpu_bar,
        memory: memory_text,
        memory_bar: memory_fraction.map_or(0.0, fraction),
        disk: disk_text,
        disk_bar,
        temperature: temperature_text,
        temperature_bar,
        system_placeholder,
        containers_summary,
        docker_placeholder,
        container_rows,
        footer,
        has_helper: true,
    }
}

fn worst_disk(data: &SystemData) -> Option<(&DiskData, f64)> {
    data.disks
        .iter()
        .filter_map(|disk| disk.fraction().map(|fraction| (disk, fraction)))
        .max_by(|a, b| a.1.total_cmp(&b.1))
}

fn fraction(value: f64) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0) as f32
    } else {
        0.0
    }
}

/// Formats a byte-per-second rate for the Server page.
pub fn format_rate(bytes_per_sec: Option<u64>) -> String {
    let Some(value) = bytes_per_sec else {
        return "–".to_owned();
    };
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let rate = value as f64;
    if rate >= GIB {
        format!("{:.1} GB/s", rate / GIB)
    } else if rate >= MIB {
        format!("{:.1} MB/s", rate / MIB)
    } else if rate >= KIB {
        format!("{:.1} KB/s", rate / KIB)
    } else {
        format!("{value} B/s")
    }
}

/// Formats uptime seconds compactly.
pub fn format_uptime(seconds: Option<f64>) -> String {
    let Some(seconds) = seconds.filter(|value| value.is_finite() && *value >= 0.0) else {
        return "–".to_owned();
    };
    let total = seconds as u64;
    let days = total / 86_400;
    let hours = (total % 86_400) / 3_600;
    let minutes = (total % 3_600) / 60;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{minutes}m")
    }
}

/// Input for Home alert calculation.
pub struct AlertInput<'a> {
    /// Helper display name.
    pub name: &'a str,
    /// True when the helper connection is signed in.
    pub connected: bool,
    /// Latest server data, if any.
    pub data: Option<&'a ServerData>,
}

/// Builds Home alerts: unreachable helpers, nearly full disks and down containers.
pub fn alerts(inputs: &[AlertInput<'_>], now: Instant) -> Vec<String> {
    let mut out = Vec::new();
    for input in inputs {
        if !input.connected {
            out.push(format!("{} unreachable", input.name));
        }
        let Some(data) = input.data else {
            continue;
        };
        let system_fresh = data.system_freshness(now, input.connected) == Freshness::Fresh;
        if system_fresh && let Some(system) = data.system() {
            for disk in &system.disks {
                if let Some(fraction) = disk.fraction()
                    && fraction >= DISK_ALERT_FRACTION
                {
                    out.push(format!(
                        "{} disk {} {:.0}% full",
                        input.name,
                        disk.label,
                        fraction * 100.0
                    ));
                }
            }
        }
        let docker_fresh = data.docker_freshness(now, input.connected) == Freshness::Fresh;
        if docker_fresh && let Some(docker) = data.docker() {
            for container in docker.containers.iter().filter(|row| row.bad) {
                out.push(format!("{} container {} down", input.name, container.name));
            }
        }
    }
    out
}

/// Joins Home alerts into one scrolling line.
pub fn home_alert_line(alerts: &[String]) -> String {
    alerts.join("  ·  ")
}

/// Formats a stale age for the Server page footer when useful.
pub fn format_age(duration: Duration) -> String {
    let seconds = duration.as_secs();
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3_600 {
        format!("{}m", seconds / 60)
    } else {
        format!("{}h", seconds / 3_600)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use serde_json::json;

    fn system_value() -> Value {
        json!({
            "host": "helper.example",
            "uptimeSec": 90061.0,
            "load1": 0.42,
            "cpuPercent": 37.0,
            "memory": {"usedBytes": 6_000_000_000u64, "totalBytes": 8_000_000_000u64},
            "temperatureC": 52.0,
            "network": {"interface": "eth0", "downBytesPerSec": 5_242_880u64, "upBytesPerSec": 2048u64},
            "disks": [
                {"label": "root", "usedBytes": 100u64, "totalBytes": 1000u64},
                {"label": "data", "usedBytes": 950u64, "totalBytes": 1000u64}
            ]
        })
    }

    fn docker_value() -> Value {
        json!({
            "running": 1,
            "total": 2,
            "containers": [
                {"name": "web", "state": "running", "health": "healthy"},
                {"name": "db", "state": "exited", "health": null}
            ],
            "truncated": false
        })
    }

    #[test]
    fn placeholder_when_no_helper() {
        let view = placeholder_server_view();
        assert!(!view.has_helper);
        assert!(!view.live);
        assert_eq!(view.picker, "No servers");
        assert_eq!(view.cpu, "–");
        assert_eq!(view.download, "–");
        assert!(view.system_placeholder.contains("Pair a helper"));
        assert!(view.docker_placeholder.contains("paired helper"));
    }

    #[test]
    fn parses_system_and_docker_values_from_helper_contract() {
        let mut data = ServerData::default();
        let now = Instant::now();
        assert!(data.apply_update("system", &system_value(), 0, 10_000, now));
        assert!(data.apply_update("docker", &docker_value(), 0, 30_000, now));
        assert!(!data.apply_update("other", &json!(1), 0, 1000, now));

        let connection = ConnectionState::Connected {
            protocol: 1,
            version: "0.1.0".to_owned(),
            modules: vec!["system".to_owned(), "docker".to_owned()],
        };
        let view = server_view(ServerViewInput {
            name: Some("Home server"),
            index: 0,
            count: 2,
            connection: Some(&connection),
            data: &data,
            now,
        });
        assert!(view.has_helper);
        assert!(view.live);
        assert_eq!(view.host, "helper.example");
        assert_eq!(view.picker, "1 / 2 · Home server");
        assert_eq!(view.status, "Live");
        assert_eq!(view.cpu, "37%");
        assert_eq!(view.memory, "75%");
        assert_eq!(view.disk, "95% · data");
        assert_eq!(view.temperature, "52°C");
        assert_eq!(view.download, "5.0 MB/s");
        assert_eq!(view.upload, "2.0 KB/s");
        assert_eq!(view.containers_summary, "1 / 2 running");
        assert_eq!(view.container_rows.len(), 2);
        assert!(view.container_rows[1].bad);
        assert!(view.system_placeholder.is_empty());
        assert!(view.docker_placeholder.is_empty());
        assert!(view.footer.contains("Containers 1/2"));
        assert!(view.footer.contains("Load 0.42"));
    }

    #[test]
    fn stale_and_disconnected_values_never_look_live() {
        let mut data = ServerData::default();
        let now = Instant::now();
        data.apply_update("system", &system_value(), 0, 1000, now);
        let connection = ConnectionState::Connected {
            protocol: 1,
            version: "0.1.0".to_owned(),
            modules: vec!["system".to_owned()],
        };
        let later = now + Duration::from_millis(2000);
        let stale = server_view(ServerViewInput {
            name: Some("Home server"),
            index: 0,
            count: 1,
            connection: Some(&connection),
            data: &data,
            now: later,
        });
        assert!(!stale.live);
        assert_eq!(stale.status, "Old figures");

        let offline = ConnectionState::Offline {
            message: "Reconnecting…".to_owned(),
        };
        let disconnected = server_view(ServerViewInput {
            name: Some("Home server"),
            index: 0,
            count: 1,
            connection: Some(&offline),
            data: &data,
            now,
        });
        assert!(!disconnected.live);
        assert!(disconnected.status.contains("Reconnecting"));
    }

    #[test]
    fn missing_module_placeholders_explain_what_is_absent() {
        let data = ServerData::default();
        let connection = ConnectionState::Connected {
            protocol: 1,
            version: "0.1.0".to_owned(),
            modules: vec![],
        };
        let view = server_view(ServerViewInput {
            name: Some("Test helper"),
            index: 0,
            count: 1,
            connection: Some(&connection),
            data: &data,
            now: Instant::now(),
        });
        assert!(view.system_placeholder.contains("does not offer system"));
        assert!(
            view.docker_placeholder
                .contains("not available on this helper")
        );
    }

    #[test]
    fn certificate_and_revoked_states_are_clear() {
        assert!(
            ConnectionState::CertificateChanged
                .status_text()
                .contains("pair again")
        );
        assert!(
            ConnectionState::Revoked
                .status_text()
                .contains("pair again")
        );
        assert!(
            ConnectionState::CredentialMissing
                .status_text()
                .contains("Credential missing")
        );
    }

    #[test]
    fn alerts_cover_unreachable_disk_full_and_down_container() {
        let mut data = ServerData::default();
        let now = Instant::now();
        data.apply_update("system", &system_value(), 0, 10_000, now);
        data.apply_update("docker", &docker_value(), 0, 30_000, now);
        let alerts = alerts(
            &[
                AlertInput {
                    name: "Home server",
                    connected: true,
                    data: Some(&data),
                },
                AlertInput {
                    name: "Office",
                    connected: false,
                    data: None,
                },
            ],
            now,
        );
        assert!(
            alerts
                .iter()
                .any(|line| line == "Home server disk data 95% full")
        );
        assert!(
            alerts
                .iter()
                .any(|line| line == "Home server container db down")
        );
        assert!(alerts.iter().any(|line| line == "Office unreachable"));
    }

    #[test]
    fn formatting_helpers_are_exact() {
        assert_eq!(format_rate(None), "–");
        assert_eq!(format_rate(Some(0)), "0 B/s");
        assert_eq!(format_rate(Some(1536)), "1.5 KB/s");
        assert_eq!(format_rate(Some(1_073_741_824)), "1.0 GB/s");
        assert_eq!(format_uptime(None), "–");
        assert_eq!(format_uptime(Some(90.0)), "1m");
        assert_eq!(format_uptime(Some(90061.0)), "1d 1h");
        assert_eq!(format_age(Duration::from_secs(65)), "1m");
    }
}
