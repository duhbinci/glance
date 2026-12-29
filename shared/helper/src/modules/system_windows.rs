//! Windows system figures read through Win32 APIs. Graphics figures come from `nvidia-smi`
//! when present, else from `gpu_windows`.
//!
//! The value keeps the Linux module's JSON shape and adds an optional `gpu` object.
//! All Win32 calls are `unsafe`; they are confined to the thin wrappers at the bottom
//! of this file, one `unsafe` block each with a `SAFETY` comment.

#![allow(unsafe_code)]

use std::ffi::c_void;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use glance_protocol::{Ident, Topic};
use serde::Serialize;
use serde_json::Value;
use tokio::time::Instant;

use windows::Win32::Foundation::FILETIME;
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfTable2, IF_TYPE_SOFTWARE_LOOPBACK, IF_TYPE_TUNNEL, MIB_IF_TABLE2,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives};
use windows::Win32::System::SystemInformation::{
    GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows::Win32::System::Threading::{CREATE_NO_WINDOW, GetSystemTimes};
use windows::Win32::System::WindowsProgramming::{DRIVE_FIXED, GetComputerNameW};
use windows::core::{PCWSTR, PWSTR};

use super::gpu_windows::GpuMeter;
use crate::module::{ActionPermission, BoxFuture, Module, ModuleContext, ModuleInfo};

const SYSTEM_TOPIC: &str = "system";
const SYSTEM_INTERVAL: Duration = Duration::from_secs(2);
const SYSTEM_TTL: Duration = Duration::from_secs(10);
/// How long to wait for `nvidia-smi` before giving up on the GPU object.
const GPU_TIMEOUT: Duration = Duration::from_millis(1500);
/// Poll interval while waiting for `nvidia-smi` to finish.
const GPU_POLL: Duration = Duration::from_millis(20);
/// Buffer for the NetBIOS computer name plus a null terminator.
const COMPUTER_NAME_LEN: usize = 16;
/// One MiB in bytes; `nvidia-smi` reports memory in MiB with `nounits`.
const MIB: u64 = 1024 * 1024;

/// Windows system figures module.
pub struct WindowsSystemModule {
    info: ModuleInfo,
    topic: Topic,
}

impl WindowsSystemModule {
    /// Creates the module.
    pub fn new() -> Result<Self, String> {
        let id = Ident::parse("system").map_err(|_| "invalid system module id".to_string())?;
        let topic = Topic::parse(SYSTEM_TOPIC).map_err(|_| "invalid system topic".to_string())?;
        let info = ModuleInfo {
            id,
            topics: vec![topic.clone()],
            actions: Vec::new(),
        };
        Ok(Self { info, topic })
    }
}

impl Module for WindowsSystemModule {
    fn info(&self) -> ModuleInfo {
        self.info.clone()
    }

    fn action_permission(&self) -> ActionPermission {
        ActionPermission::Actions
    }

    fn run(&self, ctx: ModuleContext) -> BoxFuture<'_, ()> {
        let topic = self.topic.clone();
        Box::pin(async move {
            let mut collector = Collector::new();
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
    busy: u64,
}

#[derive(Clone)]
struct NetSample {
    alias: String,
    rx_bytes: u64,
    tx_bytes: u64,
    at: Instant,
}

struct Collector {
    previous_cpu: Option<CpuTimes>,
    previous_net: Option<NetSample>,
    /// `nvidia-smi` could not be started, so it is not tried again.
    no_nvidia_smi: bool,
    gpu: Option<GpuMeter>,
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

#[derive(Debug, PartialEq, Serialize)]
pub(super) struct GpuReading {
    pub(super) name: Option<String>,
    pub(super) percent: Option<f64>,
    #[serde(rename = "temperatureC")]
    pub(super) temperature_c: Option<f64>,
    #[serde(rename = "vramUsedBytes")]
    pub(super) vram_used_bytes: Option<u64>,
    #[serde(rename = "vramTotalBytes")]
    pub(super) vram_total_bytes: Option<u64>,
}

impl Collector {
    fn new() -> Self {
        Self {
            previous_cpu: None,
            previous_net: None,
            no_nvidia_smi: false,
            gpu: None,
        }
    }

    fn reset_rates(&mut self) {
        self.gpu = None;
        self.previous_cpu = None;
        self.previous_net = None;
    }

    async fn collect(&mut self) -> Value {
        let now = Instant::now();
        let host = read_computer_name();
        let uptime_sec = read_uptime_sec();

        let cpu_percent = match read_cpu_times() {
            Some(current) => {
                let percent = self
                    .previous_cpu
                    .and_then(|previous| cpu_percent_between(previous, current));
                self.previous_cpu = Some(current);
                percent
            }
            None => {
                self.previous_cpu = None;
                None
            }
        };

        let memory = read_memory();
        let network = self.read_network(now);
        let disks = read_disks();
        let gpu = self.read_gpu().await;

        let mut map = serde_json::Map::new();
        map.insert("host".to_string(), option_string(host));
        map.insert("uptimeSec".to_string(), option_number(uptime_sec));
        map.insert("load1".to_string(), Value::Null);
        map.insert("cpuPercent".to_string(), option_number(cpu_percent));
        map.insert(
            "memory".to_string(),
            memory
                .map(|memory| serde_json::to_value(memory).unwrap_or(Value::Null))
                .unwrap_or(Value::Null),
        );
        map.insert("temperatureC".to_string(), Value::Null);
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
        map.insert(
            "gpu".to_string(),
            gpu.map(|gpu| serde_json::to_value(gpu).unwrap_or(Value::Null))
                .unwrap_or(Value::Null),
        );
        Value::Object(map)
    }

    async fn read_gpu(&mut self) -> Option<GpuReading> {
        if !self.no_nvidia_smi {
            match nvidia_command().spawn() {
                Ok(child) => {
                    if let Some(reading) = read_nvidia(child).await {
                        return Some(reading);
                    }
                }
                Err(_) => self.no_nvidia_smi = true,
            }
        }
        if self.gpu.is_none() {
            self.gpu = GpuMeter::open();
        }
        self.gpu.as_mut().map(GpuMeter::read)
    }

    fn read_network(&mut self, now: Instant) -> Option<NetworkReading> {
        let Some((alias, rx_bytes, tx_bytes)) = read_net_counters() else {
            self.previous_net = None;
            return None;
        };
        let (down, up) = network_rates(self.previous_net.as_ref(), &alias, rx_bytes, tx_bytes, now);
        let interface = alias.clone();
        self.previous_net = Some(NetSample {
            alias,
            rx_bytes,
            tx_bytes,
            at: now,
        });
        Some(NetworkReading {
            interface,
            down_bytes_per_sec: down,
            up_bytes_per_sec: up,
        })
    }
}

/// Bytes per second between two counter samples of the same interface.
/// `None` when there is no earlier sample, the interface changed, no time passed or a
/// counter went backwards.
fn network_rates(
    previous: Option<&NetSample>,
    alias: &str,
    rx_bytes: u64,
    tx_bytes: u64,
    now: Instant,
) -> (Option<u64>, Option<u64>) {
    match previous {
        Some(previous) if previous.alias == alias => {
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
    }
}

fn read_computer_name() -> Option<String> {
    let mut buffer = [0u16; COMPUTER_NAME_LEN];
    let mut size = buffer.len() as u32;
    // SAFETY: `buffer` is a valid, writable array of `size` UTF-16 units, big
    // enough for the NetBIOS computer name plus its null terminator; on success
    // `size` is updated with the name length.
    unsafe {
        GetComputerNameW(Some(PWSTR(buffer.as_mut_ptr())), &mut size).ok()?;
    }
    let len = usize::try_from(size)
        .unwrap_or(buffer.len())
        .min(buffer.len());
    let name = String::from_utf16_lossy(&buffer[..len]);
    let trimmed = name.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn read_uptime_sec() -> Option<f64> {
    // SAFETY: GetTickCount64 takes no arguments and has no preconditions.
    let millis = unsafe { GetTickCount64() };
    Some(millis as f64 / 1000.0)
}

fn read_cpu_times() -> Option<CpuTimes> {
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: the three pointers point to valid, writable FILETIME values; the call
    // fills them with the system idle, kernel and user times or returns an error.
    unsafe {
        GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).ok()?;
    }
    let idle = filetime_to_u64(idle);
    let kernel = filetime_to_u64(kernel);
    let user = filetime_to_u64(user);
    let busy = kernel.checked_add(user)?;
    let total = idle.checked_add(busy)?;
    Some(CpuTimes { total, busy })
}

fn filetime_to_u64(filetime: FILETIME) -> u64 {
    ((filetime.dwHighDateTime as u64) << 32) | filetime.dwLowDateTime as u64
}

fn cpu_percent_between(previous: CpuTimes, current: CpuTimes) -> Option<f64> {
    if current.total <= previous.total || current.busy < previous.busy {
        return None;
    }
    let total_delta = current.total - previous.total;
    if total_delta == 0 {
        return None;
    }
    let busy_delta = current.busy - previous.busy;
    if busy_delta > total_delta {
        return None;
    }
    Some(busy_delta as f64 * 100.0 / total_delta as f64)
}

fn read_memory() -> Option<MemoryReading> {
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `status` is a valid, correctly sized MEMORYSTATUSEX whose dwLength
    // field is set; the call fills the remaining fields or returns an error.
    unsafe {
        GlobalMemoryStatusEx(&mut status).ok()?;
    }
    let total = status.ullTotalPhys;
    let used = total.checked_sub(status.ullAvailPhys);
    Some(MemoryReading {
        used_bytes: used,
        total_bytes: Some(total),
    })
}

fn read_disks() -> Vec<DiskReading> {
    // SAFETY: GetLogicalDrives takes no arguments and returns a bit mask of drives.
    let drives = unsafe { GetLogicalDrives() };
    let mut readings = Vec::new();
    for index in 0..26u32 {
        if drives & (1 << index) == 0 {
            continue;
        }
        let Some(letter) = char::from_u32(u32::from(b'A') + index) else {
            continue;
        };
        let root = format!("{letter}:\\");
        let root_wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `root_wide` is a null-terminated UTF-16 path valid for the call.
        let drive_type = unsafe { GetDriveTypeW(PCWSTR(root_wide.as_ptr())) };
        if drive_type != DRIVE_FIXED {
            continue;
        }
        let mut free = 0u64;
        let mut total = 0u64;
        // SAFETY: `root_wide` is a null-terminated UTF-16 path; the free and total
        // pointers are valid, writable u64 values filled on success.
        let result = unsafe {
            GetDiskFreeSpaceExW(
                PCWSTR(root_wide.as_ptr()),
                Some(&mut free),
                Some(&mut total),
                None,
            )
        };
        let (used_bytes, total_bytes) = match result {
            Ok(()) => (total.checked_sub(free), Some(total)),
            Err(_) => (None, None),
        };
        readings.push(DiskReading {
            label: format!("{letter}:"),
            used_bytes,
            total_bytes,
        });
    }
    readings
}

/// Returns the alias and byte counters of the busiest up, non-loopback interface.
fn read_net_counters() -> Option<(String, u64, u64)> {
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    // SAFETY: `table` is a valid pointer-to-pointer; on success GetIfTable2 allocates
    // and fills a MIB_IF_TABLE2 that must later be released with FreeMibTable.
    let result = unsafe { GetIfTable2(&mut table) };
    if result.0 != 0 || table.is_null() {
        return None;
    }
    let counters = pick_busiest_interface(table);
    // SAFETY: `table` was allocated by GetIfTable2 above; FreeMibTable releases it.
    unsafe { FreeMibTable(table as *const c_void) };
    counters
}

/// Chooses the busiest up, non-loopback interface from a populated interface table.
fn pick_busiest_interface(table: *mut MIB_IF_TABLE2) -> Option<(String, u64, u64)> {
    let rows = unsafe {
        // SAFETY: callers guarantee `table` points to a MIB_IF_TABLE2 populated by
        // GetIfTable2, so NumEntries rows are laid out contiguously after the inline
        // Table array and remain valid until FreeMibTable.
        let num_entries = (*table).NumEntries as usize;
        if num_entries == 0 {
            return None;
        }
        std::slice::from_raw_parts((*table).Table.as_ptr(), num_entries)
    };
    let mut best: Option<(String, u64, u64)> = None;
    let mut best_activity = 0u64;
    for row in rows {
        if !is_hardware_interface(row.Type, row.InterfaceAndOperStatusFlags._bitfield)
            || row.OperStatus != IfOperStatusUp
        {
            continue;
        }
        let alias = wide_to_string(&row.Alias);
        if alias.is_empty() {
            continue;
        }
        let activity = row.InOctets.saturating_add(row.OutOctets);
        if best_activity < activity {
            best_activity = activity;
            best = Some((alias, row.InOctets, row.OutOctets));
        }
    }
    best
}

/// Whether an interface is a real, non-filter, non-loopback, non-tunnel adapter.
/// `flags` is the InterfaceAndOperStatusFlags bit field: bit 0 HardwareInterface,
/// bit 1 FilterInterface.
fn is_hardware_interface(if_type: u32, flags: u8) -> bool {
    let hardware = flags & 0x01 != 0;
    let filter = flags & 0x02 != 0;
    hardware && !filter && if_type != IF_TYPE_SOFTWARE_LOOPBACK && if_type != IF_TYPE_TUNNEL
}
/// Decodes a null-terminated UTF-16 buffer, trimming trailing whitespace.
pub(super) fn wide_to_string(wide: &[u16]) -> String {
    let len = wide
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..len]).trim().to_string()
}

/// `nvidia-smi` without a console window.
fn nvidia_command() -> Command {
    let mut command = Command::new("nvidia-smi");
    command.args([
        "--query-gpu=name,utilization.gpu,memory.used,memory.total,temperature.gpu",
        "--format=csv,noheader,nounits",
    ]);
    command.creation_flags(CREATE_NO_WINDOW.0);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

/// Waits for `nvidia-smi` and parses the first GPU's figures.
async fn read_nvidia(mut child: Child) -> Option<GpuReading> {
    let deadline = Instant::now() + GPU_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut text = String::new();
                if let Some(mut stdout) = child.stdout.take() {
                    let _ = stdout.read_to_string(&mut text);
                }
                if !status.success() {
                    return None;
                }
                return parse_gpu_line(text.trim());
            }
            Ok(None) => {}
            Err(_) => {
                let _ = child.kill();
                return None;
            }
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        tokio::time::sleep(GPU_POLL).await;
    }
}

/// Parses the first line of `nvidia-smi --format=csv,noheader,nounits` output.
fn parse_gpu_line(text: &str) -> Option<GpuReading> {
    let line = text.lines().next()?.trim();
    if line.is_empty() {
        return None;
    }
    let mut fields = line.splitn(5, ',');
    let name = fields
        .next()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string);
    let percent = fields.next().and_then(|field| parse_f64(field.trim()));
    let used_mib = fields.next().and_then(|field| parse_u64(field.trim()));
    let total_mib = fields.next().and_then(|field| parse_u64(field.trim()));
    let temperature_c = fields.next().and_then(|field| parse_f64(field.trim()));
    Some(GpuReading {
        name,
        percent,
        temperature_c,
        vram_used_bytes: used_mib.and_then(|mib| mib.checked_mul(MIB)),
        vram_total_bytes: total_mib.and_then(|mib| mib.checked_mul(MIB)),
    })
}

fn parse_f64(text: &str) -> Option<f64> {
    text.parse::<f64>().ok().filter(|value| value.is_finite())
}

fn parse_u64(text: &str) -> Option<u64> {
    text.parse::<u64>().ok()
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

    #[test]
    fn filetime_to_u64_combines_halves() {
        let filetime = FILETIME {
            dwLowDateTime: 0x0000_0001,
            dwHighDateTime: 0x0000_0002,
        };
        assert_eq!(filetime_to_u64(filetime), 0x0000_0002_0000_0001);
    }

    #[test]
    fn cpu_percent_between_computes_busy_delta() {
        let previous = CpuTimes {
            total: 100,
            busy: 15,
        };
        let current = CpuTimes {
            total: 200,
            busy: 30,
        };
        assert_eq!(cpu_percent_between(previous, current), Some(15.0));
    }

    #[test]
    fn cpu_percent_between_rejects_backwards_zero_and_impossible() {
        let previous = CpuTimes {
            total: 200,
            busy: 30,
        };
        let current = CpuTimes {
            total: 100,
            busy: 15,
        };
        assert_eq!(cpu_percent_between(previous, current), None);
        assert_eq!(cpu_percent_between(current, current), None);
        assert_eq!(
            cpu_percent_between(
                CpuTimes {
                    total: 100,
                    busy: 10
                },
                CpuTimes {
                    total: 150,
                    busy: 100
                }
            ),
            None
        );
    }

    #[test]
    fn parse_gpu_line_reads_all_fields() {
        let gpu = parse_gpu_line("NVIDIA GeForce RTX 4070, 12.5, 1234, 12288, 48\n").unwrap();
        assert_eq!(gpu.name.as_deref(), Some("NVIDIA GeForce RTX 4070"));
        assert_eq!(gpu.percent, Some(12.5));
        assert_eq!(gpu.temperature_c, Some(48.0));
        assert_eq!(gpu.vram_used_bytes, Some(1234 * MIB));
        assert_eq!(gpu.vram_total_bytes, Some(12288 * MIB));
    }

    #[test]
    fn parse_gpu_line_empty_and_unknown_are_null() {
        assert_eq!(parse_gpu_line(""), None);
        assert_eq!(parse_gpu_line("   \n"), None);
        let gpu = parse_gpu_line("GPU, N/A, N/A, N/A, N/A").unwrap();
        assert_eq!(gpu.name.as_deref(), Some("GPU"));
        assert_eq!(gpu.percent, None);
        assert_eq!(gpu.temperature_c, None);
        assert_eq!(gpu.vram_used_bytes, None);
        assert_eq!(gpu.vram_total_bytes, None);
    }

    #[test]
    fn parse_gpu_line_short_row_leaves_trailing_null() {
        let gpu = parse_gpu_line("GPU, 10").unwrap();
        assert_eq!(gpu.percent, Some(10.0));
        assert_eq!(gpu.temperature_c, None);
        assert_eq!(gpu.vram_total_bytes, None);
    }

    #[test]
    fn wide_to_string_stops_at_null_and_trims() {
        let mut wide = [0u16; 257];
        let name = [b'E' as u16, b't' as u16, b'h' as u16, b'0' as u16, 0];
        wide[..name.len()].copy_from_slice(&name);
        assert_eq!(wide_to_string(&wide), "Eth0");
    }

    #[test]
    fn wide_to_string_handles_missing_null_and_whitespace() {
        assert_eq!(wide_to_string(&[]), "");
        assert_eq!(wide_to_string(&[b'x' as u16, b'y' as u16]), "xy");
        assert_eq!(
            wide_to_string(&[b'a' as u16, b' ' as u16, 0, b'b' as u16]),
            "a"
        );
        assert_eq!(wide_to_string(&[b' ' as u16, b'\t' as u16, 0]), "");
    }

    #[test]
    fn filetime_to_u64_handles_zero_and_high_half() {
        assert_eq!(filetime_to_u64(FILETIME::default()), 0);
        let high = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0xFFFF_FFFF,
        };
        assert_eq!(filetime_to_u64(high), 0xFFFF_FFFF_0000_0000);
    }

    #[test]
    fn cpu_percent_between_covers_full_and_idle() {
        assert_eq!(
            cpu_percent_between(
                CpuTimes {
                    total: 100,
                    busy: 100
                },
                CpuTimes {
                    total: 200,
                    busy: 200
                }
            ),
            Some(100.0)
        );
        assert_eq!(
            cpu_percent_between(
                CpuTimes {
                    total: 100,
                    busy: 100
                },
                CpuTimes {
                    total: 250,
                    busy: 100
                }
            ),
            Some(0.0)
        );
        // A busy count that went backwards is rejected.
        assert_eq!(
            cpu_percent_between(
                CpuTimes {
                    total: 100,
                    busy: 200
                },
                CpuTimes {
                    total: 200,
                    busy: 100
                }
            ),
            None
        );
    }

    #[test]
    fn numeric_parsing_rejects_non_finite_and_invalid() {
        assert_eq!(parse_f64("1.5"), Some(1.5));
        assert_eq!(parse_f64("1e3"), Some(1000.0));
        assert_eq!(parse_f64("NaN"), None);
        assert_eq!(parse_f64("inf"), None);
        assert_eq!(parse_f64("-inf"), None);
        assert_eq!(parse_f64(""), None);
        assert_eq!(parse_u64("42"), Some(42));
        assert_eq!(parse_u64("-1"), None);
        assert_eq!(parse_u64("1.5"), None);
        assert_eq!(parse_u64("18446744073709551616"), None);
    }

    #[test]
    fn option_values_map_missing_and_non_finite_to_null() {
        assert_eq!(option_string(Some("host".into())), json!("host"));
        assert_eq!(option_string(None), Value::Null);
        assert_eq!(option_number(Some(1.5)), json!(1.5));
        assert_eq!(option_number(Some(f64::NAN)), Value::Null);
        assert_eq!(option_number(Some(f64::INFINITY)), Value::Null);
        assert_eq!(option_number(None), Value::Null);
    }

    #[test]
    fn parse_gpu_line_trims_and_rejects_bad_numbers() {
        let gpu = parse_gpu_line("  NVIDIA GPU ,  10.5 ,  100 ,  200 ,  40  ").unwrap();
        assert_eq!(gpu.name.as_deref(), Some("NVIDIA GPU"));
        assert_eq!(gpu.percent, Some(10.5));
        assert_eq!(gpu.vram_used_bytes, Some(100 * MIB));
        assert_eq!(gpu.vram_total_bytes, Some(200 * MIB));
        assert_eq!(gpu.temperature_c, Some(40.0));

        // Non-finite numbers, negative memory and overflowing MiB values become null.
        let gpu = parse_gpu_line("GPU, inf, 18446744073709551615, -1, NaN").unwrap();
        assert_eq!(gpu.percent, None);
        assert_eq!(gpu.vram_used_bytes, None);
        assert_eq!(gpu.vram_total_bytes, None);
        assert_eq!(gpu.temperature_c, None);

        // A comma inside the last field keeps it unparseable instead of panicking.
        let gpu = parse_gpu_line("GPU, 10, 100, 200, 50, extra").unwrap();
        assert_eq!(gpu.temperature_c, None);

        // An empty name is null while the other fields still parse.
        let gpu = parse_gpu_line(", 10, 100, 200, 50").unwrap();
        assert_eq!(gpu.name, None);
        assert_eq!(gpu.percent, Some(10.0));
    }

    #[test]
    fn hardware_interfaces_exclude_filters_loopback_and_tunnels() {
        assert!(is_hardware_interface(6, 0x01));
        assert!(!is_hardware_interface(6, 0x00));
        assert!(!is_hardware_interface(6, 0x02));
        assert!(!is_hardware_interface(6, 0x03));
        assert!(!is_hardware_interface(IF_TYPE_SOFTWARE_LOOPBACK, 0x01));
        assert!(!is_hardware_interface(IF_TYPE_TUNNEL, 0x01));
    }

    fn sample(alias: &str, rx: u64, tx: u64, at: Instant) -> NetSample {
        NetSample {
            alias: alias.to_string(),
            rx_bytes: rx,
            tx_bytes: tx,
            at,
        }
    }

    #[test]
    fn network_rates_need_two_samples_of_the_same_interface() {
        let now = Instant::now();
        assert_eq!(network_rates(None, "eth0", 10, 20, now), (None, None));
        let other = sample("wlan0", 10, 20, now);
        assert_eq!(
            network_rates(Some(&other), "eth0", 30, 40, now),
            (None, None)
        );
        // No time passed between the samples.
        let same = sample("eth0", 10, 20, now);
        assert_eq!(
            network_rates(Some(&same), "eth0", 30, 40, now),
            (None, None)
        );
    }

    #[test]
    fn network_rates_scale_counts_to_per_second() {
        let now = Instant::now();
        let before = sample("eth0", 1_000, 500, now - Duration::from_millis(500));
        assert_eq!(
            network_rates(Some(&before), "eth0", 2_000, 600, now),
            (Some(2000), Some(200))
        );
    }

    #[test]
    fn network_rates_ignore_reset_counters_and_saturate() {
        let now = Instant::now();
        let before = sample("eth0", 5_000, 5_000, now - Duration::from_secs(1));
        assert_eq!(
            network_rates(Some(&before), "eth0", 1, 4_999, now),
            (None, None)
        );
        // A huge delta saturates instead of wrapping.
        let before = sample("eth0", 0, 0, now - Duration::from_millis(2));
        assert_eq!(
            network_rates(Some(&before), "eth0", u64::MAX, u64::MAX, now),
            (Some(u64::MAX / 2), Some(u64::MAX / 2))
        );
    }

    #[test]
    fn reset_rates_forgets_previous_samples() {
        let mut collector = Collector::new();
        assert!(collector.previous_cpu.is_none());
        assert!(collector.previous_net.is_none());
        collector.previous_cpu = Some(CpuTimes { total: 1, busy: 1 });
        collector.previous_net = Some(sample("eth0", 1, 2, Instant::now()));
        collector.reset_rates();
        assert!(collector.previous_cpu.is_none());
        assert!(collector.previous_net.is_none());
    }

    #[test]
    fn module_metadata_is_the_system_topic_with_actions_permission() {
        let module = WindowsSystemModule::new().unwrap();
        let info = module.info();
        assert_eq!(info.id.as_str(), "system");
        assert_eq!(info.topics.len(), 1);
        assert_eq!(info.topics[0].as_str(), "system");
        assert!(info.actions.is_empty());
        assert_eq!(module.action_permission(), ActionPermission::Actions);
    }

    #[tokio::test]
    async fn collect_builds_the_full_system_value() {
        let mut collector = Collector::new();
        let value = collector.collect().await;
        let map = value.as_object().unwrap();
        assert_eq!(map.len(), 9);
        for key in [
            "host",
            "uptimeSec",
            "load1",
            "cpuPercent",
            "memory",
            "temperatureC",
            "network",
            "disks",
            "gpu",
        ] {
            assert!(map.contains_key(key), "missing {key}");
        }
        assert!(map["load1"].is_null());
        assert!(map["temperatureC"].is_null());
        // The first reading has no previous CPU sample.
        assert!(map["cpuPercent"].is_null());
        assert!(map["uptimeSec"].as_f64().unwrap() >= 0.0);
        match &map["host"] {
            Value::String(host) => assert!(!host.is_empty()),
            Value::Null => {}
            other => panic!("unexpected host {other}"),
        }
        let memory = map["memory"].as_object().unwrap();
        let total = memory["totalBytes"].as_u64().unwrap();
        assert!(total > 0);
        assert!(memory["usedBytes"].as_u64().unwrap() <= total);
        assert!(map["disks"].is_array());
        assert!(map["network"].is_object() || map["network"].is_null());
        assert!(map["gpu"].is_object() || map["gpu"].is_null());
        assert!(collector.previous_cpu.is_some());

        // A second reading reuses the first sample; the percentage stays in range.
        let second = collector.collect().await;
        let cpu = &second["cpuPercent"];
        assert!(cpu.is_null() || (0.0..=100.0).contains(&cpu.as_f64().unwrap()));
    }
}
