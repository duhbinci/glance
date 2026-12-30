//! System figures read from configurable proc and sys folders.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use glance_protocol::{Ident, Module as ModuleInfo, Topic};
use serde::Serialize;
use serde_json::Value;
use tokio::time::Instant;

use crate::module::{ActionPermission, BoxFuture, Module, ModuleContext};

const SYSTEM_TOPIC: &str = "system";
const SYSTEM_INTERVAL: Duration = Duration::from_secs(2);
const SYSTEM_TTL: Duration = Duration::from_secs(10);
const DISK_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_DISKS: usize = 8;
const TEMP_CHIPS: &[&str] = &["coretemp", "k10temp", "zenpower", "cpu_thermal"];

/// One configured disk path.
#[derive(Clone, Debug)]
pub struct DiskConfig {
    /// Label shown on the phone.
    pub label: String,
    /// Mount point or folder to stat.
    pub path: PathBuf,
}

/// Configuration for the system module.
#[derive(Clone, Debug)]
pub struct SystemConfig {
    /// Folder shaped like `/proc`.
    pub proc_dir: PathBuf,
    /// Folder shaped like `/sys`.
    pub sys_dir: PathBuf,
    /// Fixed network interface; default is the IPv4 default route.
    pub interface: Option<String>,
    /// Disks to report, at most eight.
    pub disks: Vec<DiskConfig>,
}

impl Default for SystemConfig {
    fn default() -> Self {
        Self {
            proc_dir: PathBuf::from("/proc"),
            sys_dir: PathBuf::from("/sys"),
            interface: None,
            disks: Vec::new(),
        }
    }
}

/// Linux system module.
pub struct SystemModule {
    config: SystemConfig,
    info: ModuleInfo,
    topic: Topic,
}

impl SystemModule {
    /// Creates a system module from config.
    pub fn new(config: SystemConfig) -> Result<Self, &'static str> {
        let id = Ident::parse("system").map_err(|_| "invalid system module id")?;
        let topic = Topic::parse(SYSTEM_TOPIC).map_err(|_| "invalid system topic")?;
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

impl Module for SystemModule {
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
            let mut collector = Collector::new(config);
            loop {
                ctx.wanted(&topic).await;
                while ctx.is_wanted(&topic) {
                    let value = collector.collect().await;
                    ctx.publish(&topic, value, SYSTEM_TTL);
                    tokio::time::sleep(SYSTEM_INTERVAL).await;
                }
                collector.reset_rates();
            }
        })
    }
}

#[derive(Clone, Copy)]
struct CpuTimes {
    total: u64,
    idle: u64,
}

#[derive(Clone)]
struct NetSample {
    interface: String,
    rx_bytes: u64,
    tx_bytes: u64,
    at: Instant,
}

struct Collector {
    config: SystemConfig,
    previous_cpu: Option<CpuTimes>,
    previous_net: Option<NetSample>,
    disk_flags: HashMap<String, Arc<AtomicBool>>,
}

#[derive(Serialize)]
struct MemoryReading {
    #[serde(rename = "usedBytes")]
    used_bytes: Option<u64>,
    #[serde(rename = "totalBytes")]
    total_bytes: Option<u64>,
}

#[derive(Serialize)]
struct NetworkReading {
    interface: String,
    #[serde(rename = "downBytesPerSec")]
    down_bytes_per_sec: Option<u64>,
    #[serde(rename = "upBytesPerSec")]
    up_bytes_per_sec: Option<u64>,
}

#[derive(Serialize)]
struct DiskReading {
    label: String,
    #[serde(rename = "usedBytes")]
    used_bytes: Option<u64>,
    #[serde(rename = "totalBytes")]
    total_bytes: Option<u64>,
}

impl Collector {
    fn new(config: SystemConfig) -> Self {
        let mut disk_flags = HashMap::new();
        for disk in config.disks.iter().take(MAX_DISKS) {
            disk_flags.insert(disk.label.clone(), Arc::new(AtomicBool::new(false)));
        }
        Self {
            config,
            previous_cpu: None,
            previous_net: None,
            disk_flags,
        }
    }

    fn reset_rates(&mut self) {
        self.previous_cpu = None;
        self.previous_net = None;
    }

    async fn collect(&mut self) -> Value {
        let now = Instant::now();
        let host = read_trimmed(&self.config.proc_dir.join("sys/kernel/hostname"));
        let uptime_sec = read_first_token_f64(&self.config.proc_dir.join("uptime"));
        let load1 = read_first_token_f64(&self.config.proc_dir.join("loadavg"));

        let cpu_percent = match read_cpu_times(&self.config.proc_dir.join("stat")) {
            Some(current) => {
                let percent = match self.previous_cpu {
                    Some(previous) => cpu_percent_between(previous, current),
                    None => None,
                };
                self.previous_cpu = Some(current);
                percent
            }
            None => {
                self.previous_cpu = None;
                None
            }
        };

        let memory = read_memory(&self.config.proc_dir.join("meminfo"));
        let temperature_c = read_temperature(&self.config.sys_dir.join("class/hwmon"));
        let network = self.read_network(now);
        let disks = self.read_disks().await;

        let mut map = serde_json::Map::new();
        map.insert("host".to_string(), option_string(host));
        map.insert("uptimeSec".to_string(), option_number(uptime_sec));
        map.insert("load1".to_string(), option_number(load1));
        map.insert("cpuPercent".to_string(), option_number(cpu_percent));
        map.insert(
            "memory".to_string(),
            memory
                .map(|memory| serde_json::to_value(memory).unwrap_or(Value::Null))
                .unwrap_or(Value::Null),
        );
        map.insert("temperatureC".to_string(), option_number(temperature_c));
        map.insert(
            "network".to_string(),
            network
                .map(|network| serde_json::to_value(network).unwrap_or(Value::Null))
                .unwrap_or(Value::Null),
        );
        map.insert(
            "disks".to_string(),
            serde_json::to_value(disks).unwrap_or_else(|_| Value::Array(Vec::new())),
        );
        Value::Object(map)
    }

    fn read_network(&mut self, now: Instant) -> Option<NetworkReading> {
        let interface = match &self.config.interface {
            Some(interface) if !interface.is_empty() => interface.clone(),
            _ => read_net_file(&self.config.proc_dir, "route")
                .and_then(|text| pick_default_route(&text))?,
        };
        let counter_text = read_net_file(&self.config.proc_dir, "dev");
        let counters = counter_text
            .as_deref()
            .and_then(|text| parse_interface_bytes(text, &interface));
        let Some((rx_bytes, tx_bytes)) = counters else {
            self.previous_net = None;
            return Some(NetworkReading {
                interface,
                down_bytes_per_sec: None,
                up_bytes_per_sec: None,
            });
        };
        let sample = NetSample {
            interface: interface.clone(),
            rx_bytes,
            tx_bytes,
            at: now,
        };
        let (down, up) = match &self.previous_net {
            Some(previous) if previous.interface == interface => {
                let elapsed_ms = now.saturating_duration_since(previous.at).as_millis();
                if elapsed_ms == 0 {
                    (None, None)
                } else {
                    let ms = u64::try_from(elapsed_ms).unwrap_or(u64::MAX);
                    let down = if rx_bytes >= previous.rx_bytes {
                        Some((rx_bytes - previous.rx_bytes).saturating_mul(1000) / ms)
                    } else {
                        None
                    };
                    let up = if tx_bytes >= previous.tx_bytes {
                        Some((tx_bytes - previous.tx_bytes).saturating_mul(1000) / ms)
                    } else {
                        None
                    };
                    (down, up)
                }
            }
            _ => (None, None),
        };
        self.previous_net = Some(sample);
        Some(NetworkReading {
            interface,
            down_bytes_per_sec: down,
            up_bytes_per_sec: up,
        })
    }

    async fn read_disks(&mut self) -> Vec<DiskReading> {
        let mut readings = Vec::new();
        for disk in self.config.disks.iter().take(MAX_DISKS) {
            let flag = self
                .disk_flags
                .entry(disk.label.clone())
                .or_insert_with(|| Arc::new(AtomicBool::new(false)))
                .clone();
            let (used_bytes, total_bytes) = if flag
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                let path = disk.path.clone();
                let task_flag = Arc::clone(&flag);
                let mut task = tokio::task::spawn_blocking(move || {
                    let result = stat_disk(&path);
                    task_flag.store(false, Ordering::SeqCst);
                    result
                });
                match tokio::time::timeout(DISK_TIMEOUT, &mut task).await {
                    Ok(Ok(result)) => result.unwrap_or((None, None)),
                    Ok(Err(_)) => {
                        flag.store(false, Ordering::SeqCst);
                        (None, None)
                    }
                    Err(_) => {
                        // The blocking task keeps running; the flag stays set so the next
                        // collection cycle does not start a second stat for this disk.
                        (None, None)
                    }
                }
            } else {
                (None, None)
            };
            readings.push(DiskReading {
                label: disk.label.clone(),
                used_bytes,
                total_bytes,
            });
        }
        readings
    }
}

pub(super) fn stat_disk(path: &Path) -> Option<(Option<u64>, Option<u64>)> {
    let stats = rustix::fs::statvfs(path).ok()?;
    let block_size = if stats.f_frsize > 0 {
        stats.f_frsize
    } else {
        stats.f_bsize
    };
    let blocks = stats.f_blocks as u64;
    let free = stats.f_bfree as u64;
    let available = stats.f_bavail as u64;
    let used_blocks = blocks.saturating_sub(free);
    let used = used_blocks.saturating_mul(block_size);
    let total = used_blocks
        .saturating_add(available)
        .saturating_mul(block_size);
    Some((Some(used), Some(total)))
}

fn read_trimmed(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn read_first_token_f64(path: &Path) -> Option<f64> {
    let text = std::fs::read_to_string(path).ok()?;
    let token = text.split_whitespace().next()?;
    token.parse::<f64>().ok().filter(|value| value.is_finite())
}

fn read_cpu_times(path: &Path) -> Option<CpuTimes> {
    let text = std::fs::read_to_string(path).ok()?;
    let line = text.lines().next()?;
    let mut tokens = line.split_whitespace();
    if tokens.next()? != "cpu" {
        return None;
    }
    let mut values = [0u64; 8];
    for value in &mut values {
        *value = tokens.next()?.parse::<u64>().ok()?;
    }
    let total = values.iter().copied().try_fold(0u64, u64::checked_add)?;
    let idle = values[3].checked_add(values[4])?;
    Some(CpuTimes { total, idle })
}

fn cpu_percent_between(previous: CpuTimes, current: CpuTimes) -> Option<f64> {
    if current.total <= previous.total || current.idle < previous.idle {
        return None;
    }
    let total_delta = current.total - previous.total;
    if total_delta == 0 {
        return None;
    }
    let idle_delta = current.idle - previous.idle;
    if idle_delta > total_delta {
        return None;
    }
    let busy = total_delta - idle_delta;
    Some(busy as f64 * 100.0 / total_delta as f64)
}

fn read_memory(path: &Path) -> Option<MemoryReading> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut total_kib = None;
    let mut available_kib = None;
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(name) = parts.next() else {
            continue;
        };
        let Some(value) = parts.next() else {
            continue;
        };
        let Ok(kib) = value.parse::<u64>() else {
            continue;
        };
        match name {
            "MemTotal:" => total_kib = Some(kib),
            "MemAvailable:" => available_kib = Some(kib),
            _ => {}
        }
    }
    if total_kib.is_none() && available_kib.is_none() {
        return None;
    }
    let total_bytes = total_kib.map(|kib| kib.saturating_mul(1024));
    let available_bytes = available_kib.map(|kib| kib.saturating_mul(1024));
    let used_bytes = match (total_bytes, available_bytes) {
        (Some(total), Some(available)) if total >= available => Some(total - available),
        _ => None,
    };
    Some(MemoryReading {
        used_bytes,
        total_bytes,
    })
}

fn read_temperature(hwmon_dir: &Path) -> Option<f64> {
    let entries = std::fs::read_dir(hwmon_dir).ok()?;
    let mut hottest: Option<f64> = None;
    for entry in entries.flatten() {
        let dir = entry.path();
        let Ok(name) = std::fs::read_to_string(dir.join("name")) else {
            continue;
        };
        if !TEMP_CHIPS.contains(&name.trim()) {
            continue;
        }
        let Ok(inputs) = std::fs::read_dir(&dir) else {
            continue;
        };
        for input in inputs.flatten() {
            let Some(file_name) = input.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if !file_name.starts_with("temp") || !file_name.ends_with("_input") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(input.path()) else {
                continue;
            };
            let Ok(milli) = text.trim().parse::<i64>() else {
                continue;
            };
            let celsius = milli as f64 / 1000.0;
            hottest = Some(match hottest {
                Some(current) => current.max(celsius),
                None => celsius,
            });
        }
    }
    hottest
}

fn read_net_file(proc_dir: &Path, name: &str) -> Option<String> {
    let primary = proc_dir.join("1").join("net").join(name);
    match std::fs::read_to_string(primary) {
        Ok(text) => Some(text),
        Err(_) => std::fs::read_to_string(proc_dir.join("net").join(name)).ok(),
    }
}

fn pick_default_route(route_text: &str) -> Option<String> {
    for line in route_text.lines().skip(1) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() >= 8 && fields[1] == "00000000" && fields[7] == "00000000" {
            return Some(fields[0].to_string());
        }
    }
    None
}

fn parse_interface_bytes(table: &str, interface: &str) -> Option<(u64, u64)> {
    for line in table.lines() {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        if name.trim() != interface {
            continue;
        }
        let fields: Vec<&str> = rest.split_whitespace().collect();
        if fields.len() < 16 {
            return None;
        }
        let rx = fields[0].parse::<u64>().ok()?;
        let tx = fields[8].parse::<u64>().ok()?;
        return Some((rx, tx));
    }
    None
}

fn option_string(value: Option<String>) -> Value {
    value.map(Value::String).unwrap_or(Value::Null)
}

fn option_number(value: Option<f64>) -> Value {
    match value {
        Some(number) => serde_json::Number::from_f64(number)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        None => Value::Null,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp_dir() -> PathBuf {
        let mut random = [0u8; 8];
        getrandom::fill(&mut random).unwrap();
        let suffix: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let dir = std::env::temp_dir().join(format!(
            "glance-system-test-{}-{suffix}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_file(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, text).unwrap();
    }

    fn setup_fixture() -> (PathBuf, PathBuf) {
        let root = temp_dir();
        let proc_dir = root.join("proc");
        let sys_dir = root.join("sys");
        write_file(&proc_dir.join("sys/kernel/hostname"), "helper.example\n");
        write_file(&proc_dir.join("uptime"), "123.45 67.89\n");
        write_file(&proc_dir.join("loadavg"), "0.25 0.5 0.75 1/100 123\n");
        write_file(
            &proc_dir.join("stat"),
            "cpu  10 0 5 80 5 0 0 0 1000 1000\ncpu0 1 2 3 4 5 6 7 8 9 10\n",
        );
        write_file(
            &proc_dir.join("meminfo"),
            "MemTotal:       1000 kB\nMemFree: 100 kB\nMemAvailable:    400 kB\n",
        );
        write_file(
            &proc_dir.join("1/net/route"),
            "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
             eth0\t00000000\t01234567\t0003\t0\t0\t0\t00000000\t0\t0\t0\n\
             wlan0\t00000001\t01234567\t0003\t0\t0\t0\t00000000\t0\t0\t0\n",
        );
        write_file(
            &proc_dir.join("net/dev"),
            "Inter-|   Receive                                                |  Transmit\n\
             face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed\n\
             eth0: 1000 0 0 0 0 0 0 0 500 0 0 0 0 0 0 0\n\
             wlan0: 10 0 0 0 0 0 0 0 10 0 0 0 0 0 0 0\n",
        );
        write_file(&sys_dir.join("class/hwmon/hwmon0/name"), "coretemp\n");
        write_file(&sys_dir.join("class/hwmon/hwmon0/temp1_input"), "45000\n");
        write_file(&sys_dir.join("class/hwmon/hwmon0/temp2_input"), "52000\n");
        write_file(&sys_dir.join("class/hwmon/hwmon1/name"), "k10temp\n");
        write_file(&sys_dir.join("class/hwmon/hwmon1/temp1_input"), "48000\n");
        write_file(&sys_dir.join("class/hwmon/hwmon2/name"), "other\n");
        write_file(&sys_dir.join("class/hwmon/hwmon2/temp1_input"), "999000\n");
        (proc_dir, sys_dir)
    }

    #[tokio::test]
    async fn fixture_exact_values_and_guest_ignored() {
        let root = temp_dir();
        let (proc_dir, sys_dir) = setup_fixture();
        let disk_path = root.join("disk");
        std::fs::create_dir_all(&disk_path).unwrap();
        let missing_path = root.join("missing-disk");
        let config = SystemConfig {
            proc_dir: proc_dir.clone(),
            sys_dir: sys_dir.clone(),
            interface: None,
            disks: vec![
                DiskConfig {
                    label: "data".to_string(),
                    path: disk_path,
                },
                DiskConfig {
                    label: "missing".to_string(),
                    path: missing_path,
                },
            ],
        };
        let mut collector = Collector::new(config.clone());
        let first = collector.collect().await;
        assert_eq!(first["host"], json!("helper.example"));
        assert_eq!(first["uptimeSec"], json!(123.45));
        assert_eq!(first["load1"], json!(0.25));
        assert_eq!(first["cpuPercent"], Value::Null);
        assert_eq!(
            first["memory"],
            json!({"usedBytes": 600u64 * 1024, "totalBytes": 1000u64 * 1024})
        );
        assert_eq!(first["temperatureC"], json!(52.0));
        assert_eq!(
            first["network"],
            json!({"interface": "eth0", "downBytesPerSec": null, "upBytesPerSec": null})
        );
        let disks = first["disks"].as_array().unwrap();
        assert_eq!(disks.len(), 2);
        assert_eq!(disks[0]["label"], json!("data"));
        assert!(disks[0]["usedBytes"].as_u64().is_some());
        assert!(disks[0]["totalBytes"].as_u64().unwrap() > 0);
        assert_eq!(
            disks[1],
            json!({"label": "missing", "usedBytes": null, "totalBytes": null})
        );

        // Second reading: guest fields are huge but the first eight fields give 15%.
        write_file(
            &proc_dir.join("stat"),
            "cpu  20 0 10 160 10 0 0 0 999999 999999\n",
        );
        let second = collector.collect().await;
        assert_eq!(second["cpuPercent"], json!(15.0));
    }

    #[tokio::test]
    async fn missing_sensor_is_null_and_rest_survives() {
        let (proc_dir, _fixture_sys) = setup_fixture();
        let sys_dir = temp_dir();
        let config = SystemConfig {
            proc_dir,
            sys_dir,
            interface: Some("eth0".to_string()),
            disks: Vec::new(),
        };
        let mut collector = Collector::new(config);
        let value = collector.collect().await;
        assert_eq!(value["temperatureC"], Value::Null);
        assert_eq!(value["host"], json!("helper.example"));
        assert_eq!(collector.collect().await["disks"], json!([]));
    }

    #[test]
    fn route_and_counter_choice() {
        let route = "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT\n\
                     wlan0\t00000001\t00000000\t0003\t0\t0\t0\t00000000\t0\t0\t0\n\
                     eth0\t00000000\t00000000\t0003\t0\t0\t0\t00000000\t0\t0\t0\n";
        assert_eq!(pick_default_route(route).as_deref(), Some("eth0"));
        let table = "h\nh\neth0: 100 0 0 0 0 0 0 0 50 0 0 0 0 0 0 0\n";
        assert_eq!(parse_interface_bytes(table, "eth0"), Some((100, 50)));
        assert_eq!(parse_interface_bytes(table, "missing"), None);
    }

    #[tokio::test]
    async fn network_rates_exact_and_backwards_counter_null() {
        let (proc_dir, _sys) = setup_fixture();
        let config = SystemConfig {
            proc_dir: proc_dir.clone(),
            sys_dir: temp_dir(),
            interface: None,
            disks: Vec::new(),
        };
        let mut collector = Collector::new(config);
        let t0 = Instant::now();
        let first = collector.read_network(t0).unwrap();
        assert_eq!(first.interface, "eth0");
        assert_eq!(first.down_bytes_per_sec, None);
        assert_eq!(first.up_bytes_per_sec, None);

        write_file(
            &proc_dir.join("net/dev"),
            "h\nh\neth0: 3000 0 0 0 0 0 0 0 1500 0 0 0 0 0 0 0\n",
        );
        let second = collector.read_network(t0 + Duration::from_secs(2)).unwrap();
        assert_eq!(second.down_bytes_per_sec, Some(1000));
        assert_eq!(second.up_bytes_per_sec, Some(500));

        write_file(
            &proc_dir.join("net/dev"),
            "h\nh\neth0: 100 0 0 0 0 0 0 0 100 0 0 0 0 0 0 0\n",
        );
        let third = collector.read_network(t0 + Duration::from_secs(4)).unwrap();
        assert_eq!(third.down_bytes_per_sec, None);
        assert_eq!(third.up_bytes_per_sec, None);
    }

    #[test]
    fn cpu_percent_ignores_guest_and_rejects_backwards() {
        let prev = CpuTimes {
            total: 100,
            idle: 85,
        };
        let cur = CpuTimes {
            total: 200,
            idle: 170,
        };
        assert_eq!(cpu_percent_between(prev, cur), Some(15.0));
        assert_eq!(
            cpu_percent_between(
                CpuTimes {
                    total: 200,
                    idle: 170
                },
                prev
            ),
            None
        );
        let root = temp_dir();
        let stat = root.join("stat");
        write_file(&stat, "cpu 1 2 3 4 5 6 7 8 100 200\n");
        let parsed = read_cpu_times(&stat).unwrap();
        assert_eq!(parsed.total, 36);
        assert_eq!(parsed.idle, 9);
    }

    #[test]
    fn ipv6_default_route_and_missing_host() {
        let root = temp_dir();
        assert_eq!(read_trimmed(&root.join("missing")), None);
        let proc_dir = temp_dir();
        // Primary 1/net is missing, so net/route is used as fallback.
        write_file(
            &proc_dir.join("net/route"),
            "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT\n\
             enp1s0\t00000000\t00000000\t0003\t0\t0\t0\t00000000\t0\t0\t0\n",
        );
        write_file(
            &proc_dir.join("net/dev"),
            "h\nh\nenp1s0: 10 0 0 0 0 0 0 0 20 0 0 0 0 0 0 0\n",
        );
        let text = read_net_file(&proc_dir, "route").unwrap();
        assert_eq!(pick_default_route(&text).as_deref(), Some("enp1s0"));
    }
}
