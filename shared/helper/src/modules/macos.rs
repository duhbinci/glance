//! Mac modules: `system` figures and the `media` session (now playing, transport and volume).
//!
//! Everything is read through the tools that come with macOS (`top`, `vm_stat`, `netstat`,
//! `osascript`), so there is no unsafe code and the parsing is tested on any Unix machine. The
//! values have the same fields as those of the Linux and Windows modules.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use glance_protocol::{Action, Ident, Module as ModuleInfo, Topic};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Notify;
use tokio::time::Instant;

use super::system::{DiskConfig, stat_disk};
use crate::module::{ActionFuture, ActionPermission, BoxFuture, Module, ModuleContext};

const SYSTEM_TTL: Duration = Duration::from_secs(10);
const SYSTEM_PAUSE: Duration = Duration::from_secs(1);
const MEDIA_TTL: Duration = Duration::from_secs(8);
const MEDIA_POLL: Duration = Duration::from_secs(2);
/// Longest wait for one tool. `osascript` waits while macOS asks for permission.
const TOOL_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_DISKS: usize = 8;
/// Between two fields of a player's answer.
const FIELD: char = '\u{1f}';

/// Runs a tool and returns what it printed; `None` when it fails or takes too long.
async fn tool(program: &str, args: &[&str]) -> Option<String> {
    let child = tokio::process::Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(TOOL_TIMEOUT, child).await.ok()?.ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

async fn script(text: &str) -> Option<String> {
    tool("/usr/bin/osascript", &["-e", text])
        .await
        .map(|text| text.trim_end_matches('\n').to_owned())
}

/// The name of this Mac, as in System Settings.
pub async fn computer_name() -> Option<String> {
    let name = tool("/usr/sbin/scutil", &["--get", "ComputerName"]).await?;
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// Mac system figures.
pub struct MacSystemModule {
    disks: Vec<DiskConfig>,
    topic: Topic,
    info: ModuleInfo,
}

impl MacSystemModule {
    /// Creates the module; without disks it reports the start-up disk.
    pub fn new(disks: Vec<DiskConfig>) -> Result<Self, &'static str> {
        let topic = Topic::parse("system").map_err(|_| "invalid system topic")?;
        let disks = if disks.is_empty() {
            vec![DiskConfig {
                label: "Disk".to_owned(),
                path: PathBuf::from("/System/Volumes/Data"),
            }]
        } else {
            disks
        };
        Ok(Self {
            disks,
            info: ModuleInfo {
                id: Ident::parse("system").map_err(|_| "invalid system module id")?,
                topics: vec![topic.clone()],
                actions: Vec::new(),
            },
            topic,
        })
    }
}

/// Bytes received and sent by one interface at a moment.
struct NetSample {
    interface: String,
    bytes: (u64, u64),
    at: Instant,
}

impl Module for MacSystemModule {
    fn info(&self) -> ModuleInfo {
        self.info.clone()
    }

    fn action_permission(&self) -> ActionPermission {
        ActionPermission::Actions
    }

    fn run(&self, ctx: ModuleContext) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let host = computer_name().await;
            loop {
                ctx.wanted(&self.topic).await;
                let mut previous = None;
                while ctx.is_wanted(&self.topic) {
                    let value = self.read(host.as_deref(), &mut previous).await;
                    ctx.publish(&self.topic, value, SYSTEM_TTL);
                    tokio::time::sleep(SYSTEM_PAUSE).await;
                }
            }
        })
    }
}

impl MacSystemModule {
    async fn read(&self, host: Option<&str>, previous: &mut Option<NetSample>) -> Value {
        // The second sample of `top` covers the second between the two.
        let (top, facts, pages, route, counters) = tokio::join!(
            tool("/usr/bin/top", &["-l", "2", "-n", "0", "-s", "1"]),
            tool(
                "/usr/sbin/sysctl",
                &["-n", "hw.memsize", "kern.boottime", "vm.loadavg"]
            ),
            tool("/usr/bin/vm_stat", &[]),
            tool("/sbin/route", &["-n", "get", "default"]),
            tool("/usr/sbin/netstat", &["-ibn"]),
        );
        let facts = facts.as_deref().map(parse_facts).unwrap_or_default();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let interface = route.as_deref().and_then(parse_default_interface);
        let network = interface.map(|interface| {
            let bytes = counters
                .as_deref()
                .and_then(|text| parse_interface_bytes(text, &interface));
            let sample = bytes.map(|bytes| NetSample {
                interface: interface.clone(),
                bytes,
                at: Instant::now(),
            });
            let rates = match (previous.as_ref(), &sample) {
                (Some(before), Some(after)) => rates_between(before, after),
                _ => None,
            };
            *previous = sample;
            json!({
                "interface": interface,
                "downBytesPerSec": rates.map(|rates| rates.0),
                "upBytesPerSec": rates.map(|rates| rates.1),
            })
        });
        let used = pages.as_deref().and_then(parse_used_memory);
        json!({
            "host": host,
            "uptimeSec": facts.boot_sec.map(|boot| now.saturating_sub(boot)),
            "load1": facts.load1,
            "cpuPercent": top.as_deref().and_then(parse_cpu),
            "memory": (used.is_some() || facts.memory.is_some())
                .then(|| json!({"usedBytes": used, "totalBytes": facts.memory})),
            "temperatureC": null,
            "network": network,
            "disks": self.read_disks().await,
        })
    }

    async fn read_disks(&self) -> Vec<Value> {
        let disks: Vec<DiskConfig> = self.disks.iter().take(MAX_DISKS).cloned().collect();
        tokio::task::spawn_blocking(move || {
            disks
                .iter()
                .map(|disk| {
                    let (used, total) = disk_bytes(&disk.path);
                    json!({"label": disk.label, "usedBytes": used, "totalBytes": total})
                })
                .collect()
        })
        .await
        .unwrap_or_default()
    }
}

fn disk_bytes(path: &Path) -> (Option<u64>, Option<u64>) {
    stat_disk(path).unwrap_or((None, None))
}

fn rates_between(before: &NetSample, after: &NetSample) -> Option<(u64, u64)> {
    let ms = u64::try_from(after.at.saturating_duration_since(before.at).as_millis()).ok()?;
    if ms == 0 || before.interface != after.interface {
        return None;
    }
    let rate = |old: u64, new: u64| Some(new.checked_sub(old)?.saturating_mul(1000) / ms);
    Some((
        rate(before.bytes.0, after.bytes.0)?,
        rate(before.bytes.1, after.bytes.1)?,
    ))
}

#[derive(Debug, Default, PartialEq)]
struct Facts {
    memory: Option<u64>,
    boot_sec: Option<u64>,
    load1: Option<f64>,
}

/// Reads `sysctl -n hw.memsize kern.boottime vm.loadavg`, one value to a line.
fn parse_facts(text: &str) -> Facts {
    let mut lines = text.lines();
    let memory = lines.next().and_then(|line| line.trim().parse().ok());
    let boot_sec = lines.next().and_then(|line| {
        let rest = line.split_once("sec = ")?.1;
        rest.split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse()
            .ok()
    });
    let load1 = lines.next().and_then(|line| {
        line.trim_matches(|c: char| c == '{' || c == '}' || c.is_whitespace())
            .split_whitespace()
            .next()
            .and_then(parse_number)
    });
    Facts {
        memory,
        boot_sec,
        load1,
    }
}

/// Busy time from the last "CPU usage: 5.1% user, 3.2% sys, 91.6% idle" line of `top`.
fn parse_cpu(text: &str) -> Option<f64> {
    let line = text
        .lines()
        .rev()
        .find_map(|line| line.trim().strip_prefix("CPU usage:"))?;
    let idle = line
        .split(',')
        .find_map(|part| part.trim().strip_suffix("% idle"))
        .and_then(parse_number)?;
    Some((100.0 - idle).clamp(0.0, 100.0))
}

/// Memory in use as Activity Monitor counts it: apps, wired and compressed.
fn parse_used_memory(text: &str) -> Option<u64> {
    let page: u64 = text
        .split_once("page size of ")?
        .1
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    let pages = |name: &str| -> Option<u64> {
        text.lines()
            .find_map(|line| line.trim().strip_prefix(name)?.strip_prefix(':'))
            .and_then(|value| value.trim().trim_end_matches('.').parse().ok())
    };
    let apps = pages("Anonymous pages")?.saturating_sub(pages("Pages purgeable").unwrap_or(0));
    let used = apps + pages("Pages wired down")? + pages("Pages occupied by compressor")?;
    Some(used.saturating_mul(page))
}

/// The interface of `route -n get default`.
fn parse_default_interface(text: &str) -> Option<String> {
    text.lines()
        .find_map(|line| line.trim().strip_prefix("interface:"))
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
}

/// Bytes in and out of an interface from `netstat -ibn`. Only its link row counts everything, and
/// its address column may be empty, so the columns are taken from the right.
fn parse_interface_bytes(text: &str, interface: &str) -> Option<(u64, u64)> {
    text.lines().find_map(|line| {
        let columns: Vec<&str> = line.split_whitespace().collect();
        if columns.first() != Some(&interface) || !columns.get(2)?.starts_with("<Link#") {
            return None;
        }
        let from_right =
            |place: usize| columns.get(columns.len().checked_sub(place)?)?.parse().ok();
        Some((from_right(5)?, from_right(2)?))
    })
}

/// A number as AppleScript or a tool prints it, with either decimal sign.
fn parse_number(text: &str) -> Option<f64> {
    text.trim()
        .replace(',', ".")
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
}

/// A player that can be asked what it plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Player {
    Music,
    Spotify,
}

impl Player {
    const ALL: [Self; 2] = [Self::Music, Self::Spotify];

    /// The name of its process and in AppleScript.
    fn app(self) -> &'static str {
        match self {
            Self::Music => "Music",
            Self::Spotify => "Spotify",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Music => "Apple Music",
            Self::Spotify => "Spotify",
        }
    }

    /// What one second is in the durations it reports.
    fn duration_unit_ms(self) -> f64 {
        match self {
            Self::Music => 1000.0,
            Self::Spotify => 1.0,
        }
    }

    /// Asks only a running player: naming one in a script would start it.
    async fn is_running(self) -> bool {
        tool("/usr/bin/pgrep", &["-x", self.app()]).await.is_some()
    }

    async fn now_playing(self) -> Option<NowPlaying> {
        let answer = script(&format!(
            "set d to character id 31\n\
             tell application \"{}\"\n\
             set s to player state as text\n\
             if s is \"stopped\" then return s\n\
             set t to current track\n\
             return s & d & (name of t) & d & (artist of t) & d & (album of t) & d & \
             (player position as text) & d & (duration of t as text)\n\
             end tell",
            self.app()
        ))
        .await?;
        parse_player(self, &answer)
    }
}

#[derive(Clone, Debug, PartialEq)]
struct NowPlaying {
    player: Player,
    title: String,
    artist: String,
    album: String,
    playing: bool,
    position_ms: u64,
    duration_ms: u64,
}

fn parse_player(player: Player, answer: &str) -> Option<NowPlaying> {
    let mut fields = answer.split(FIELD);
    let state = fields.next()?;
    let title = fields.next()?.trim().to_owned();
    let artist = fields.next()?.trim().to_owned();
    let album = fields.next()?.trim().to_owned();
    let ms = |text: Option<&str>, unit: f64| {
        let value = text.and_then(parse_number).unwrap_or(0.0) * unit;
        value.clamp(0.0, 1e12) as u64
    };
    let position_ms = ms(fields.next(), 1000.0);
    let duration_ms = ms(fields.next(), player.duration_unit_ms());
    (!title.is_empty()).then_some(NowPlaying {
        player,
        title,
        artist,
        album,
        playing: state == "playing",
        position_ms,
        duration_ms,
    })
}

/// "50,false" into 0.5 and not muted. An output without a volume, such as HDMI, has none.
fn parse_volume(text: &str) -> Option<(f64, bool)> {
    let (volume, muted) = text.split_once(FIELD)?;
    let volume = parse_number(volume)?.clamp(0.0, 100.0);
    Some((volume / 100.0, muted.trim() == "true"))
}

fn track_id(now: &NowPlaying) -> String {
    let mut hash = Sha256::new();
    for part in [&now.title, &now.artist, &now.album] {
        hash.update(part.as_bytes());
        hash.update([0u8]);
    }
    hash.finalize()
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn media_value(now: Option<&NowPlaying>, volume: Option<(f64, bool)>) -> Value {
    let text = |text: &str| (!text.is_empty()).then(|| text.to_owned());
    json!({
        "source": now.map(|now| now.player.label()),
        "title": now.map(|now| now.title.as_str()),
        "artist": now.and_then(|now| text(&now.artist)),
        "album": now.and_then(|now| text(&now.album)),
        "playing": now.is_some_and(|now| now.playing),
        "positionMs": now.map(|now| now.position_ms),
        "durationMs": now.map(|now| now.duration_ms).filter(|ms| *ms > 0),
        "volume": volume.map(|(volume, _)| volume),
        "muted": volume.is_some_and(|(_, muted)| muted),
        "trackId": now.map(track_id),
    })
}

const ACTIONS: [(&str, &str); 6] = [
    ("previous", "Previous"),
    ("play_pause", "Play or pause"),
    ("next", "Next"),
    ("volume_up", "Volume up"),
    ("volume_down", "Volume down"),
    ("mute", "Mute"),
];

/// The script for an action. Transport goes to `player`, volume to the Mac.
fn action_script(action: &str, player: Option<Player>) -> Result<String, String> {
    let transport = |command: &str| {
        player
            .map(|player| format!("tell application \"{}\" to {command}", player.app()))
            .ok_or_else(|| "nothing is playing".to_owned())
    };
    let step = |sign: char| {
        format!("set volume output volume ((output volume of (get volume settings)) {sign} 5)")
    };
    match action {
        "previous" => transport("previous track"),
        "play_pause" => transport("playpause"),
        "next" => transport("next track"),
        "volume_up" => Ok(step('+')),
        "volume_down" => Ok(step('-')),
        "mute" => {
            Ok("set volume output muted (not (output muted of (get volume settings)))".to_owned())
        }
        _ => Err("unknown action".to_owned()),
    }
}

/// Music and Spotify on this Mac, with the output volume.
pub struct MacMediaModule {
    topic: Topic,
    info: ModuleInfo,
    /// The player last seen, which the transport buttons control.
    player: Mutex<Option<Player>>,
    acted: Notify,
}

impl MacMediaModule {
    /// Creates the media module.
    pub fn new() -> Result<Self, &'static str> {
        let topic = Topic::parse("media").map_err(|_| "invalid media topic")?;
        let actions = ACTIONS
            .iter()
            .map(|(id, label)| {
                Ident::parse(id).map(|id| Action {
                    id,
                    label: (*label).to_owned(),
                })
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| "invalid media action")?;
        Ok(Self {
            info: ModuleInfo {
                id: Ident::parse("media").map_err(|_| "invalid media module id")?,
                topics: vec![topic.clone()],
                actions,
            },
            topic,
            player: Mutex::new(None),
            acted: Notify::new(),
        })
    }

    /// What plays now; a playing player goes before a paused one.
    async fn now_playing(&self) -> Option<NowPlaying> {
        let mut found: Option<NowPlaying> = None;
        for player in Player::ALL {
            if !player.is_running().await {
                continue;
            }
            if let Some(now) = player.now_playing().await
                && (now.playing || found.is_none())
            {
                let playing = now.playing;
                found = Some(now);
                if playing {
                    break;
                }
            }
        }
        *self.lock_player() = found.as_ref().map(|now| now.player);
        found
    }

    fn lock_player(&self) -> std::sync::MutexGuard<'_, Option<Player>> {
        match self.player.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

impl Module for MacMediaModule {
    fn info(&self) -> ModuleInfo {
        self.info.clone()
    }

    fn action_permission(&self) -> ActionPermission {
        ActionPermission::Media
    }

    fn run(&self, ctx: ModuleContext) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            loop {
                ctx.wanted(&self.topic).await;
                while ctx.is_wanted(&self.topic) {
                    let volume = script(
                        "set v to get volume settings\n\
                         return (output volume of v as text) & (character id 31) & (output muted of v as text)",
                    );
                    let (now, volume) = tokio::join!(self.now_playing(), volume);
                    let volume = volume.as_deref().and_then(parse_volume);
                    ctx.publish(&self.topic, media_value(now.as_ref(), volume), MEDIA_TTL);
                    tokio::select! {
                        () = tokio::time::sleep(MEDIA_POLL) => {}
                        () = self.acted.notified() => {}
                    }
                }
            }
        })
    }

    fn handle_action(&self, action: &Ident) -> ActionFuture<'_> {
        let action = action.as_str().to_owned();
        Box::pin(async move {
            let player = *self.lock_player();
            let text = action_script(&action, player)?;
            let done = script(&text).await;
            self.acted.notify_one();
            done.map(|_| ())
                .ok_or_else(|| "the Mac did not allow or finish this".to_owned())
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_last_cpu_sample_counts() {
        let text = "Processes: 500 total\nCPU usage: 40.0% user, 20.0% sys, 40.0% idle\n\
                    Processes: 501 total\nCPU usage: 5.12% user, 3.25% sys, 91.63% idle \n";
        assert!((parse_cpu(text).unwrap() - 8.37).abs() < 1e-9);
        assert_eq!(parse_cpu("Processes: 1"), None);
    }

    #[test]
    fn sysctl_facts_are_read_line_by_line() {
        let text = "17179869184\n{ sec = 1767000000, usec = 123 } Mon Dec 29 12:00:00 2025\n{ 2.31 2.05 1.98 }\n";
        assert_eq!(
            parse_facts(text),
            Facts {
                memory: Some(17_179_869_184),
                boot_sec: Some(1_767_000_000),
                load1: Some(2.31),
            }
        );
        assert_eq!(parse_facts(""), Facts::default());
    }

    #[test]
    fn used_memory_is_apps_wired_and_compressed() {
        let text = "Mach Virtual Memory Statistics: (page size of 16384 bytes)\n\
                    Pages free:                               10000.\n\
                    Pages wired down:                          2000.\n\
                    Pages purgeable:                            100.\n\
                    Anonymous pages:                           5100.\n\
                    Pages occupied by compressor:              3000.\n";
        assert_eq!(parse_used_memory(text), Some(10_000 * 16_384));
        assert_eq!(parse_used_memory("page size of x"), None);
    }

    #[test]
    fn network_bytes_come_from_the_link_row_of_the_default_interface() {
        let route =
            "   route to: default\n    gateway: 192.0.2.1\n  interface: en0\n      flags: <UP>\n";
        assert_eq!(parse_default_interface(route).as_deref(), Some("en0"));
        let table = "Name       Mtu   Network       Address            Ipkts Ierrs     Ibytes    Opkts Oerrs     Obytes  Coll\n\
                     lo0        16384 <Link#1>                          100     0       5000      100     0       5000     0\n\
                     en0        1500  <Link#6>    aa:bb:cc:dd:ee:ff 90000     0  123456789    40000     0    9876543     0\n\
                     en0        1500  192.0.2       192.0.2.7         90000     -  1             40000     -    2     -\n";
        assert_eq!(
            parse_interface_bytes(table, "en0"),
            Some((123_456_789, 9_876_543))
        );
        assert_eq!(parse_interface_bytes(table, "lo0"), Some((5000, 5000)));
        assert_eq!(parse_interface_bytes(table, "en1"), None);
        let start = Instant::now();
        let sample = |bytes, ms| NetSample {
            interface: "en0".to_owned(),
            bytes,
            at: start + Duration::from_millis(ms),
        };
        assert_eq!(
            rates_between(&sample((1000, 500), 0), &sample((5000, 1500), 2000)),
            Some((2000, 500))
        );
        assert_eq!(
            rates_between(&sample((9, 9), 0), &sample((1, 1), 1000)),
            None
        );
    }

    #[test]
    fn players_report_seconds_or_milliseconds() {
        let answer = "playing\u{1f}Song, one\u{1f}Artist\u{1f}\u{1f}61,5\u{1f}200.25";
        let now = parse_player(Player::Music, answer).unwrap();
        assert_eq!((now.position_ms, now.duration_ms), (61_500, 200_250));
        let value = media_value(Some(&now), Some((0.5, false)));
        assert_eq!(value["source"], "Apple Music");
        assert_eq!(value["title"], "Song, one");
        assert_eq!(value["album"], Value::Null);
        assert_eq!(value["playing"], true);
        assert_eq!(value["trackId"].as_str().unwrap().len(), 16);

        let answer = "paused\u{1f}T\u{1f}A\u{1f}B\u{1f}3\u{1f}200250";
        let now = parse_player(Player::Spotify, answer).unwrap();
        assert_eq!((now.playing, now.duration_ms), (false, 200_250));
        assert_eq!(parse_player(Player::Music, "stopped"), None);

        let idle = media_value(None, None);
        assert_eq!(idle["title"], Value::Null);
        assert_eq!(idle["playing"], false);
        assert_eq!(idle["volume"], Value::Null);
    }

    #[test]
    fn volume_may_be_missing() {
        assert_eq!(parse_volume("50\u{1f}true"), Some((0.5, true)));
        assert_eq!(parse_volume("missing value\u{1f}false"), None);
    }

    #[test]
    fn actions_go_to_the_player_or_the_mac() {
        assert_eq!(
            action_script("next", Some(Player::Spotify)).unwrap(),
            "tell application \"Spotify\" to next track"
        );
        assert!(action_script("play_pause", None).is_err());
        assert!(action_script("volume_up", None).unwrap().contains("+ 5"));
        assert!(action_script("format_disk", None).is_err());
        let module = MacMediaModule::new().unwrap();
        for action in module.info().actions {
            assert!(action_script(action.id.as_str(), Some(Player::Music)).is_ok());
        }
        assert_eq!(MacSystemModule::new(Vec::new()).unwrap().disks.len(), 1);
    }
}
