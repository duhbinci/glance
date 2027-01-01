//! Server page model and Home alerts from helper `system` and `docker` topics.
//!
//! All values carry their age and lifetime. A value from a disconnected helper
//! is never shown as live: it becomes old or missing, and Home alerts.

use std::time::{Duration, Instant};

use glance_core::Timestamp;
use serde_json::Value;

use crate::usage_focus::{
    ACTIVITY_DAYS, AiActivity, DayActivity, ProviderId, UsageMeter, UsageProvider,
};

use crate::work::{
    AiSession, FailedAction, GithubWork, MyPullRequest, ReviewRequest, ShipData,
    ShippedPullRequest, WorkData, when_text,
};

/// Disk usage fraction that raises an alert on Home.
pub const DISK_ALERT_FRACTION: f64 = 0.9;
/// Maximum container rows shown on the Server page.
pub const MAX_CONTAINER_ROWS: usize = 6;
/// Maximum active downloads accepted from one helper update.
pub const MAX_ACTIVE_DOWNLOADS: usize = 5;
/// Maximum media activity or upcoming rows shown on the Server page.
pub const MAX_MEDIA_ROWS: usize = 4;
/// Maximum media items accepted from one helper update.
const MAX_MEDIA_ITEMS: usize = 40;
/// Maximum sessions, pull requests and runs accepted from helper topics.
const MAX_WORK_ROWS: usize = 8;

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
    /// Graphics card figures, when the helper reports them.
    pub gpu: Option<GpuData>,
}

/// Graphics card figures from the `system` topic's `gpu` object.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GpuData {
    /// Card name such as `NVIDIA GeForce RTX 4070`.
    pub name: Option<String>,
    /// Load percentage.
    pub percent: Option<f64>,
    /// Temperature in Celsius.
    pub temperature_c: Option<f64>,
    /// Video memory used bytes.
    pub vram_used: Option<u64>,
    /// Video memory total bytes.
    pub vram_total: Option<u64>,
}

/// Parsed `media` topic: what the helper's computer is playing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaData {
    /// Friendly player name such as `Spotify`.
    pub source: Option<String>,
    /// Track title; `None` means nothing is playing.
    pub title: Option<String>,
    /// Track artist.
    pub artist: Option<String>,
    /// Album name.
    pub album: Option<String>,
    /// True while playing.
    pub playing: bool,
    /// Position in milliseconds when the value was sent.
    pub position_ms: Option<u64>,
    /// Track length in milliseconds.
    pub duration_ms: Option<u64>,
    /// Output volume from 0 to 1.
    pub volume: Option<f64>,
    /// True when the output is muted.
    pub muted: bool,
    /// Stable id for the current track.
    pub track_id: Option<String>,
}

/// The latest `media` value with the timing needed to advance its position.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaState {
    /// Parsed value.
    pub data: MediaData,
    /// Helper-reported age of the value on arrival.
    pub age_ms: u64,
    /// When the value arrived.
    pub received_at: Instant,
    /// Cover for this track from `media.cover`, when the helper sent one.
    pub cover: Option<MediaCover>,
    /// Loudness of each part of this track from `media.levels`; empty when unknown.
    pub levels: Vec<Option<u8>>,
}

impl MediaState {
    /// Playback position at `now`, advanced locally while playing and capped
    /// at the track length.
    pub fn position_at(&self, now: Instant) -> Option<u64> {
        let base = self.data.position_ms?;
        let position = if self.data.playing {
            let elapsed = now.saturating_duration_since(self.received_at).as_millis();
            let elapsed = u64::try_from(elapsed).unwrap_or(u64::MAX);
            base.saturating_add(self.age_ms).saturating_add(elapsed)
        } else {
            base
        };
        Some(match self.data.duration_ms {
            Some(duration) if duration > 0 => position.min(duration),
            _ => position,
        })
    }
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

/// Parsed `downloads` topic: qBittorrent transfer rates and active torrents.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DownloadsData {
    /// True when the helper has a qBittorrent URL and usable credentials.
    pub configured: bool,
    /// Current total download speed in bytes per second.
    pub down_bps: u64,
    /// Current total upload speed in bytes per second.
    pub up_bps: u64,
    /// Active torrents, fastest first, bounded by [`MAX_ACTIVE_DOWNLOADS`].
    pub active: Vec<DownloadRow>,
    /// Short error reported by the helper, if any.
    pub error: Option<String>,
}

/// One active torrent from the `downloads` topic.
#[derive(Clone, Debug, PartialEq)]
pub struct DownloadRow {
    /// Torrent name.
    pub name: String,
    /// Completion fraction, 0..=1.
    pub progress: f64,
    /// Current download speed in bytes per second.
    pub down_bps: u64,
    /// Remaining seconds, when known.
    pub eta_sec: Option<u64>,
    /// qBittorrent state text.
    pub state: String,
}

impl DownloadRow {
    /// True when the torrent reports an error state.
    pub fn bad(&self) -> bool {
        let state = self.state.to_ascii_lowercase();
        state.contains("error") || state.contains("missing")
    }

    /// Compact status line: percent, state, speed and ETA when known.
    pub fn detail_text(&self) -> String {
        let mut parts = vec![format!("{:.0}%", self.progress * 100.0)];
        if !self.state.is_empty() {
            parts.push(self.state.clone());
        }
        if self.down_bps > 0 {
            parts.push(format_rate(Some(self.down_bps)));
        }
        if let Some(secs) = self.eta_sec {
            parts.push(format_eta(secs));
        }
        parts.join(" \u{00b7} ")
    }
}

/// Parsed `activity` or `upcoming` topic from the media library module.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaItemsData {
    /// Recent imports or upcoming releases, in helper order.
    pub items: Vec<MediaItemRow>,
    /// Short error reported by the helper, if any.
    pub error: Option<String>,
}

/// One media activity or upcoming entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaItemRow {
    /// Show or movie title.
    pub title: String,
    /// Episode code, year or episode title.
    pub sub: String,
    /// Event instant in Unix milliseconds.
    pub at: Option<Timestamp>,
    /// `tv`, `movie` or `err`.
    pub kind: String,
    /// `sonarr`, `radarr` or `mediarium`.
    pub source: String,
    /// True for a series Sonarr treats as anime.
    pub anime: bool,
    /// True for the first episode of a season.
    pub premiere: bool,
}

/// Prepared row for the Downloads panel on the Server page.
#[derive(Clone, Debug, PartialEq)]
pub struct DownloadViewRow {
    /// Torrent name.
    pub name: String,
    /// Percent, state, speed and ETA.
    pub detail: String,
    /// Completion fraction passed to Slint.
    pub progress: f32,
    /// True for error states.
    pub bad: bool,
    /// qBittorrent state text.
    pub state: String,
    /// Download speed in bytes per second.
    pub down_bps: u64,
    /// Remaining seconds, when known.
    pub eta_sec: Option<u64>,
}

/// Prepared row for the Activity or Upcoming panels on the Server page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaViewRow {
    /// Entry title.
    pub title: String,
    /// Subtitle, source and relative time.
    pub detail: String,
    /// True for unreadable entries.
    pub bad: bool,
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

/// Latest topic values from one helper.
#[derive(Clone, Debug, Default)]
pub struct ServerData {
    system: Option<TopicEntry<SystemData>>,
    docker: Option<TopicEntry<DockerData>>,
    media: Option<TopicEntry<MediaData>>,
    cover: Option<MediaCover>,
    levels: Option<MediaLevels>,
    usage: std::collections::BTreeMap<ProviderId, TopicEntry<UsageProvider>>,
    ai_activity: Option<AiActivity>,
    work: Option<TopicEntry<WorkData>>,
    ship: Option<TopicEntry<ShipData>>,
    downloads: Option<TopicEntry<DownloadsData>>,
    activity: Option<TopicEntry<MediaItemsData>>,
    upcoming: Option<TopicEntry<MediaItemsData>>,
}

impl ServerData {
    /// Whether this helper has ever sent downloads or media library values.
    pub(crate) fn has_library(&self) -> bool {
        self.downloads.is_some() || self.activity.is_some() || self.upcoming.is_some()
    }
}

/// Parsed `media.levels` topic: how loud each part of a track was.
#[derive(Clone, Debug, PartialEq, Eq)]
struct MediaLevels {
    title: String,
    bins: Vec<Option<u8>>,
}

/// Parses the `media.levels` value; malformed values give `None`.
fn parse_media_levels(value: &Value) -> Option<MediaLevels> {
    let bins = value.get("bins")?.as_array()?;
    if bins.len() != crate::ridge::BINS {
        return None;
    }
    Some(MediaLevels {
        title: value.get("title")?.as_str()?.trim().to_owned(),
        bins: bins
            .iter()
            .map(|bin| u8::try_from(bin.as_u64()?.min(100)).ok())
            .collect(),
    })
}

/// Parsed `media.cover` topic: the current track's thumbnail as JPEG bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaCover {
    /// Track the thumbnail belongs to.
    pub track_id: String,
    /// JPEG bytes; `None` when the track has no thumbnail.
    pub jpeg: Option<std::sync::Arc<[u8]>>,
}

/// Parses the `media.cover` value; malformed values give `None`.
/// Largest base64 cover string accepted before decoding.
pub const MAX_COVER_BASE64_LEN: usize = 128 * 1024;

pub fn parse_media_cover(value: &Value) -> Option<MediaCover> {
    use base64::Engine as _;
    let track_id = value.get("trackId")?.as_str()?.to_owned();
    let jpeg = value
        .get("jpeg")
        .and_then(Value::as_str)
        .filter(|text| text.len() <= MAX_COVER_BASE64_LEN)
        .and_then(|text| base64::engine::general_purpose::STANDARD.decode(text).ok())
        .map(std::sync::Arc::from);
    Some(MediaCover { track_id, jpeg })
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
            "media" => {
                self.media = Some(TopicEntry {
                    data: parse_media(value),
                    age_ms,
                    ttl_ms,
                    received_at,
                });
                true
            }
            "media.levels" => {
                self.levels = parse_media_levels(value);
                true
            }
            "media.cover" => {
                self.cover = parse_media_cover(value);
                true
            }
            "ai.claude" => {
                let data = parse_ai_claude(value);
                self.set_usage(ProviderId::Claude, data, age_ms, ttl_ms, received_at);
                true
            }
            "ai.codex" => {
                let data = parse_ai_codex(value);
                self.set_usage(ProviderId::Codex, data, age_ms, ttl_ms, received_at);
                true
            }
            "ai.opencode" => {
                let data = parse_ai_opencode(value);
                self.set_usage(ProviderId::OpenCodeGo, data, age_ms, ttl_ms, received_at);
                true
            }
            "ai.activity" => {
                self.ai_activity = parse_ai_activity(value);
                true
            }
            "work" => {
                self.work = Some(TopicEntry {
                    data: parse_helper_work(value),
                    age_ms,
                    ttl_ms,
                    received_at,
                });
                true
            }
            "ship" => {
                self.ship = Some(TopicEntry {
                    data: parse_helper_ship(value),
                    age_ms,
                    ttl_ms,
                    received_at,
                });
                true
            }
            "downloads" => {
                self.downloads = Some(TopicEntry {
                    data: parse_downloads(value),
                    age_ms,
                    ttl_ms,
                    received_at,
                });
                true
            }
            "activity" => {
                self.activity = Some(TopicEntry {
                    data: parse_media_items(value),
                    age_ms,
                    ttl_ms,
                    received_at,
                });
                true
            }
            "upcoming" => {
                self.upcoming = Some(TopicEntry {
                    data: parse_media_items(value),
                    age_ms,
                    ttl_ms,
                    received_at,
                });
                true
            }
            _ => false,
        }
    }

    fn set_usage(
        &mut self,
        id: ProviderId,
        data: Option<UsageProvider>,
        age_ms: u64,
        ttl_ms: u64,
        received_at: Instant,
    ) {
        match data {
            Some(data) => {
                self.usage.insert(
                    id,
                    TopicEntry {
                        data,
                        age_ms,
                        ttl_ms,
                        received_at,
                    },
                );
            }
            None => {
                self.usage.remove(&id);
            }
        }
    }

    /// The cover for `track_id`, if the helper sent one for that track.
    pub fn cover_for(&self, track_id: Option<&str>) -> Option<&MediaCover> {
        let cover = self.cover.as_ref()?;
        (Some(cover.track_id.as_str()) == track_id && cover.jpeg.is_some()).then_some(cover)
    }

    /// The `media` value while it is fresh; old or missing values give `None`.
    pub fn media(&self, now: Instant, connected: bool) -> Option<MediaState> {
        let entry = self.media.as_ref()?;
        (entry.freshness(now, connected) == Freshness::Fresh).then(|| MediaState {
            data: entry.data.clone(),
            age_ms: entry.age_ms,
            received_at: entry.received_at,
            cover: self.cover_for(entry.data.track_id.as_deref()).cloned(),
            // Levels of the previous track must not shape the new one.
            levels: self
                .levels
                .as_ref()
                .filter(|levels| {
                    entry.data.title.as_deref().map(str::trim) == Some(levels.title.as_str())
                })
                .map(|levels| levels.bins.clone())
                .unwrap_or_default(),
        })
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

    /// Freshness of one AI usage topic.
    pub fn usage_freshness(&self, id: ProviderId, now: Instant, connected: bool) -> Freshness {
        self.usage
            .get(&id)
            .map_or(Freshness::Missing, |entry| entry.freshness(now, connected))
    }

    /// Freshness of the `work` topic.
    pub fn work_freshness(&self, now: Instant, connected: bool) -> Freshness {
        self.work
            .as_ref()
            .map_or(Freshness::Missing, |entry| entry.freshness(now, connected))
    }

    /// Freshness of the `ship` topic.
    pub fn ship_freshness(&self, now: Instant, connected: bool) -> Freshness {
        self.ship
            .as_ref()
            .map_or(Freshness::Missing, |entry| entry.freshness(now, connected))
    }

    /// Freshness of the `downloads` topic.
    pub fn downloads_freshness(&self, now: Instant, connected: bool) -> Freshness {
        self.downloads
            .as_ref()
            .map_or(Freshness::Missing, |entry| entry.freshness(now, connected))
    }

    /// Freshness of the `activity` topic.
    pub fn activity_freshness(&self, now: Instant, connected: bool) -> Freshness {
        self.activity
            .as_ref()
            .map_or(Freshness::Missing, |entry| entry.freshness(now, connected))
    }

    /// Freshness of the `upcoming` topic.
    pub fn upcoming_freshness(&self, now: Instant, connected: bool) -> Freshness {
        self.upcoming
            .as_ref()
            .map_or(Freshness::Missing, |entry| entry.freshness(now, connected))
    }

    /// Fresh AI usage from this helper; stale or disconnected values are left out.
    pub fn usage(&self, now: Instant, connected: bool) -> Vec<UsageProvider> {
        self.usage
            .values()
            .filter(|entry| entry.freshness(now, connected) == Freshness::Fresh)
            .map(|entry| entry.data.clone())
            .collect()
    }

    /// The last AI activity this helper sent. It names its day, so it does not expire.
    pub fn ai_activity(&self) -> Option<&AiActivity> {
        self.ai_activity.as_ref()
    }

    /// Fresh GitHub work and sessions from this helper.
    pub fn work(&self, now: Instant, connected: bool) -> Option<&WorkData> {
        let entry = self.work.as_ref()?;
        (entry.freshness(now, connected) == Freshness::Fresh).then_some(&entry.data)
    }

    /// Fresh merged PRs and failed runs from this helper.
    pub fn ship(&self, now: Instant, connected: bool) -> Option<&ShipData> {
        let entry = self.ship.as_ref()?;
        (entry.freshness(now, connected) == Freshness::Fresh).then_some(&entry.data)
    }

    /// Latest downloads value when available.
    pub fn downloads(&self) -> Option<&DownloadsData> {
        self.downloads.as_ref().map(|entry| &entry.data)
    }

    /// Latest media activity when available.
    pub fn activity(&self) -> Option<&MediaItemsData> {
        self.activity.as_ref().map(|entry| &entry.data)
    }

    /// Latest upcoming media when available.
    pub fn upcoming(&self) -> Option<&MediaItemsData> {
        self.upcoming.as_ref().map(|entry| &entry.data)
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
        gpu: object.get("gpu").and_then(parse_gpu),
    }
}

fn short_text(value: Option<&Value>, limit: usize) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(|text| text.chars().take(limit).collect())
}

fn parse_gpu(value: &Value) -> Option<GpuData> {
    let map = value.as_object()?;
    Some(GpuData {
        name: short_text(map.get("name"), 64),
        percent: map.get("percent").and_then(Value::as_f64),
        temperature_c: map.get("temperatureC").and_then(Value::as_f64),
        vram_used: map.get("vramUsedBytes").and_then(Value::as_u64),
        vram_total: map.get("vramTotalBytes").and_then(Value::as_u64),
    })
}

/// Parses the `media` topic value; unknown or malformed fields become `None`.
pub fn parse_media(value: &Value) -> MediaData {
    let Some(map) = value.as_object() else {
        return MediaData::default();
    };
    MediaData {
        source: short_text(map.get("source"), 48),
        title: short_text(map.get("title"), 200),
        artist: short_text(map.get("artist"), 200),
        album: short_text(map.get("album"), 200),
        playing: map.get("playing").and_then(Value::as_bool).unwrap_or(false),
        position_ms: map.get("positionMs").and_then(Value::as_u64),
        duration_ms: map.get("durationMs").and_then(Value::as_u64),
        volume: map
            .get("volume")
            .and_then(Value::as_f64)
            .filter(|volume| volume.is_finite())
            .map(|volume| volume.clamp(0.0, 1.0)),
        muted: map.get("muted").and_then(Value::as_bool).unwrap_or(false),
        track_id: short_text(map.get("trackId"), 128),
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

fn optional_text(value: Option<&Value>, limit: usize) -> Option<String> {
    short_text(value, limit).filter(|text| !text.is_empty())
}

fn timestamp_ms(value: Option<&Value>) -> Option<Timestamp> {
    let raw = value?;
    let millis = raw
        .as_i64()
        .or_else(|| raw.as_u64().and_then(|value| i64::try_from(value).ok()))?;
    Timestamp::from_millisecond(millis).ok()
}

fn non_negative_u64(value: Option<&Value>) -> Option<u64> {
    let raw = value?;
    raw.as_u64().or_else(|| {
        raw.as_i64()
            .filter(|value| *value >= 0)
            .and_then(|value| u64::try_from(value).ok())
    })
}

fn parse_pct(value: Option<&Value>) -> Option<f64> {
    value
        .and_then(Value::as_f64)
        .filter(|pct| pct.is_finite())
        .map(|pct| pct.clamp(0.0, 100.0))
}

fn parse_claude_window(value: &Value, label: &str) -> Option<UsageMeter> {
    let map = value.as_object()?;
    Some(UsageMeter {
        label: label.to_owned(),
        pct: parse_pct(map.get("pct"))?,
        resets_at: Some(timestamp_ms(map.get("resetsAt"))?),
        limited: false,
    })
}

fn usage_provider(id: ProviderId, at: Timestamp, meters: Vec<UsageMeter>) -> Option<UsageProvider> {
    (!meters.is_empty()).then(|| UsageProvider {
        id,
        name: id.name().to_owned(),
        at,
        meters,
        error: None,
    })
}

/// Parses the `ai.claude` topic.
pub fn parse_ai_claude(value: &Value) -> Option<UsageProvider> {
    let map = value.as_object()?;
    let at = timestamp_ms(map.get("at"))?;
    let meters = [("fiveHour", "5-hour"), ("weekly", "Weekly")]
        .into_iter()
        .filter_map(|(key, label)| parse_claude_window(map.get(key)?, label))
        .collect();
    usage_provider(ProviderId::Claude, at, meters)
}

/// Parses the `ai.activity` topic.
pub fn parse_ai_activity(value: &Value) -> Option<AiActivity> {
    let day = value.get("day")?.as_str()?.parse().ok()?;
    let parse_day = |value: &Value| -> Option<DayActivity> {
        Some(DayActivity {
            written: value.get(0)?.as_u64()?,
            read: value.get(1)?.as_u64()?,
            replies: value.get(2)?.as_u64()?,
            sessions: value.get(3)?.as_u64()?,
        })
    };
    let mut tools: Vec<(ProviderId, [DayActivity; ACTIVITY_DAYS])> = value
        .get("tools")?
        .as_array()?
        .iter()
        .take(8)
        .filter_map(|tool| {
            let id = ProviderId::from_key(tool.get("id")?.as_str()?)?;
            let days: Option<Vec<DayActivity>> = tool
                .get("days")?
                .as_array()?
                .iter()
                .map(parse_day)
                .collect();
            Some((id, days?.try_into().ok()?))
        })
        .collect();
    tools.sort_by_key(|(id, _)| *id);
    tools.dedup_by_key(|(id, _)| *id);
    if tools.is_empty() {
        return None;
    }
    let models = value
        .get("models")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(8)
        .filter_map(|model| {
            let id: String = model.get("id")?.as_str()?.chars().take(64).collect();
            Some((id, model.get("written")?.as_u64()?))
        })
        .collect();
    Some(AiActivity { day, tools, models })
}

/// Window name for a length in minutes.
pub fn window_label(minutes: u64) -> String {
    match minutes {
        300 => "5-hour".to_owned(),
        1440 => "Daily".to_owned(),
        10_080 => "Weekly".to_owned(),
        43_200 => "Monthly".to_owned(),
        m if m >= 1440 && m % 1440 == 0 => format!("{}-day", m / 1440),
        m => format!("{}-hour", (m.saturating_add(30) / 60).max(1)),
    }
}

/// Parses the `ai.codex` topic.
pub fn parse_ai_codex(value: &Value) -> Option<UsageProvider> {
    parse_windows(ProviderId::Codex, value)
}

/// Parses the `ai.opencode` topic.
pub fn parse_ai_opencode(value: &Value) -> Option<UsageProvider> {
    parse_windows(ProviderId::OpenCodeGo, value)
}

/// Usage as a list of windows named by their length.
fn parse_windows(id: ProviderId, value: &Value) -> Option<UsageProvider> {
    let map = value.as_object()?;
    let at = timestamp_ms(map.get("at"))?;
    let mut windows: Vec<(u64, UsageMeter)> = map
        .get("meters")?
        .as_array()?
        .iter()
        .take(8)
        .filter_map(|meter| {
            let minutes = non_negative_u64(meter.get("minutes")).filter(|m| *m > 0)?;
            let meter = UsageMeter {
                label: window_label(minutes),
                pct: parse_pct(meter.get("pct"))?,
                resets_at: timestamp_ms(meter.get("resetsAt")),
                limited: meter.get("limited").and_then(Value::as_bool) == Some(true),
            };
            Some((minutes, meter))
        })
        .collect();
    windows.sort_by_key(|(minutes, _)| *minutes);
    windows.dedup_by(|a, b| a.1.label == b.1.label);
    windows.truncate(3);
    let meters = windows.into_iter().map(|(_, meter)| meter).collect();
    usage_provider(id, at, meters)
}

/// Converts helper CI wording (`pass|fail|pending|none`) to the phone wording.
pub fn helper_ci(value: Option<&Value>) -> String {
    let text = value
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    match text.as_str() {
        "pass" | "success" => "SUCCESS".to_owned(),
        "fail" | "failure" | "error" => "FAILURE".to_owned(),
        "pending" | "expected" => "PENDING".to_owned(),
        "none" | "" => String::new(),
        other => other.to_ascii_uppercase(),
    }
}

/// Converts helper review wording (`approved|changes|pending`) to the phone wording.
pub fn helper_review(value: Option<&Value>) -> String {
    let text = value
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    match text.as_str() {
        "approved" | "approve" => "APPROVED".to_owned(),
        "changes" | "changes_requested" | "changes-requested" => "CHANGES_REQUESTED".to_owned(),
        "pending" | "review_required" | "review-required" | "" => "PENDING".to_owned(),
        other => other.to_ascii_uppercase(),
    }
}

/// Converts helper deploy wording (`ok|running|failed|none`) to the phone wording.
pub fn helper_deploy(value: Option<&Value>) -> String {
    let text = value
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    match text.as_str() {
        "ok" | "success" => "success".to_owned(),
        "failed" | "failure" => "failure".to_owned(),
        "running" | "pending" => "running".to_owned(),
        "none" | "" => "none".to_owned(),
        "timed_out" | "cancelled" => text,
        other => other.to_owned(),
    }
}

fn parse_helper_sessions(value: Option<&Value>) -> Vec<AiSession> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .take(MAX_WORK_ROWS)
                .filter_map(|item| {
                    let map = item.as_object()?;
                    let title = map
                        .get("title")
                        .or_else(|| map.get("project"))
                        .or_else(|| map.get("name"))
                        .and_then(Value::as_str)
                        .map(|text| text.chars().take(140).collect::<String>())
                        .filter(|text| !text.is_empty())
                        .unwrap_or_else(|| "Session".to_owned());
                    let tool =
                        optional_text(map.get("tool"), 32).unwrap_or_else(|| "claude".to_owned());
                    let status = optional_text(map.get("status").or_else(|| map.get("state")), 32)
                        .unwrap_or_else(|| "idle".to_owned())
                        .to_ascii_lowercase();
                    let since = timestamp_ms(map.get("since").or_else(|| map.get("sinceAt")));
                    Some(AiSession {
                        title,
                        tool,
                        status,
                        since,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_helper_github_work(value: &Value) -> Option<GithubWork> {
    let map = value.as_object()?;
    let review_requests = map
        .get("reviewRequests")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .take(MAX_WORK_ROWS)
                .filter_map(|item| {
                    let map = item.as_object()?;
                    Some(ReviewRequest {
                        title: optional_text(map.get("title"), 140)
                            .unwrap_or_else(|| "Pull request".to_owned()),
                        repo: optional_text(map.get("repo"), 60)
                            .unwrap_or_else(|| "repo".to_owned()),
                        number: map.get("number").and_then(Value::as_u64).unwrap_or(0),
                        ci: helper_ci(map.get("ci")),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let my_prs = map
        .get("myPrs")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .take(MAX_WORK_ROWS)
                .filter_map(|item| {
                    let map = item.as_object()?;
                    Some(MyPullRequest {
                        title: optional_text(map.get("title"), 140)
                            .unwrap_or_else(|| "Pull request".to_owned()),
                        repo: optional_text(map.get("repo"), 60)
                            .unwrap_or_else(|| "repo".to_owned()),
                        number: map.get("number").and_then(Value::as_u64).unwrap_or(0),
                        review: helper_review(map.get("review")),
                        ci: helper_ci(map.get("ci")),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(GithubWork {
        review_requests,
        my_prs,
        error: optional_text(map.get("error"), 120),
    })
}

/// Parses the helper `work` topic into sessions and GitHub work.
pub fn parse_helper_work(value: &Value) -> WorkData {
    let Some(map) = value.as_object() else {
        return WorkData::default();
    };
    WorkData {
        sessions: parse_helper_sessions(map.get("sessions")),
        github: map.get("github").and_then(parse_helper_github_work),
    }
}

/// Parses the helper `ship` topic into merged PRs and failed Action runs.
pub fn parse_helper_ship(value: &Value) -> ShipData {
    let Some(map) = value.as_object() else {
        return ShipData::default();
    };
    let shipped = map
        .get("shipped")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .take(MAX_WORK_ROWS)
                .filter_map(|item| {
                    let map = item.as_object()?;
                    let at = timestamp_ms(map.get("at"))?;
                    Some(ShippedPullRequest {
                        title: optional_text(map.get("title"), 140)
                            .unwrap_or_else(|| "Pull request".to_owned()),
                        repo: optional_text(map.get("repo"), 60)
                            .unwrap_or_else(|| "repo".to_owned()),
                        number: map.get("number").and_then(Value::as_u64).unwrap_or(0),
                        at,
                        deploy: helper_deploy(map.get("deploy")),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let failed = map
        .get("failed")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .take(MAX_WORK_ROWS)
                .filter_map(|item| {
                    let map = item.as_object()?;
                    let at = timestamp_ms(map.get("at"))?;
                    Some(FailedAction {
                        name: optional_text(map.get("name"), 80)
                            .unwrap_or_else(|| "Workflow".to_owned()),
                        repo: optional_text(map.get("repo"), 60)
                            .unwrap_or_else(|| "repo".to_owned()),
                        branch: optional_text(map.get("branch"), 80)
                            .unwrap_or_else(|| "main".to_owned()),
                        at,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    ShipData {
        shipped,
        failed,
        error: optional_text(map.get("error"), 120),
    }
}

/// Parses the `downloads` topic value from the qBittorrent helper module.
pub fn parse_downloads(value: &Value) -> DownloadsData {
    let Some(map) = value.as_object() else {
        return DownloadsData::default();
    };
    let active = map
        .get("active")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .take(MAX_ACTIVE_DOWNLOADS)
                .filter_map(|item| {
                    let map = item.as_object()?;
                    Some(DownloadRow {
                        name: optional_text(map.get("name"), 120)
                            .unwrap_or_else(|| "download".to_owned()),
                        progress: map
                            .get("progress")
                            .and_then(Value::as_f64)
                            .filter(|value| value.is_finite())
                            .unwrap_or(0.0)
                            .clamp(0.0, 1.0),
                        down_bps: map.get("downBps").and_then(Value::as_u64).unwrap_or(0),
                        eta_sec: non_negative_u64(map.get("etaSec")),
                        state: optional_text(map.get("state"), 32)
                            .unwrap_or_else(|| "unknown".to_owned()),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    DownloadsData {
        configured: map
            .get("configured")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        down_bps: map.get("downBps").and_then(Value::as_u64).unwrap_or(0),
        up_bps: map.get("upBps").and_then(Value::as_u64).unwrap_or(0),
        active,
        error: optional_text(map.get("error"), 120),
    }
}

/// Parses the `activity` or `upcoming` topic value from the media library.
pub fn parse_media_items(value: &Value) -> MediaItemsData {
    let Some(map) = value.as_object() else {
        return MediaItemsData::default();
    };
    let items = map
        .get("items")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .take(MAX_MEDIA_ITEMS)
                .filter_map(|item| {
                    let map = item.as_object()?;
                    Some(MediaItemRow {
                        title: optional_text(map.get("title"), 140)
                            .unwrap_or_else(|| "Untitled".to_owned()),
                        sub: optional_text(map.get("sub"), 120).unwrap_or_default(),
                        at: timestamp_ms(map.get("at")),
                        kind: optional_text(map.get("kind"), 16)
                            .unwrap_or_else(|| "tv".to_owned())
                            .to_ascii_lowercase(),
                        source: optional_text(map.get("source"), 16)
                            .unwrap_or_default()
                            .to_ascii_lowercase(),
                        anime: map.get("anime").and_then(Value::as_bool).unwrap_or(false),
                        premiere: map
                            .get("premiere")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    MediaItemsData {
        items,
        error: optional_text(map.get("error"), 120),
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
    /// Current wall clock for relative timestamps in media rows.
    pub now_wall: Timestamp,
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
    /// qBittorrent transfer rate summary.
    pub downloads_summary: String,
    /// Downloads placeholder shown when rows are unavailable.
    pub downloads_placeholder: String,
    /// Active torrent rows, fastest first.
    pub download_rows: Vec<DownloadViewRow>,
    /// Media activity placeholder shown when rows are unavailable.
    pub activity_placeholder: String,
    /// Recent media activity rows.
    pub activity_rows: Vec<MediaViewRow>,
    /// Upcoming media placeholder shown when rows are unavailable.
    pub upcoming_placeholder: String,
    /// Upcoming media rows.
    pub upcoming_rows: Vec<MediaViewRow>,
    /// Every recent import. Kept while the helper is away: the past does not go stale.
    pub activity_items: Vec<MediaItemRow>,
    /// Every known release ahead. Kept while the helper is away.
    pub upcoming_items: Vec<MediaItemRow>,
    /// Footer line with Up/Containers/Load.
    pub footer: String,
    /// True when a helper is paired and selected.
    pub has_helper: bool,
    /// Graphics card figures from the selected helper.
    pub gpu: Option<GpuData>,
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
        downloads_summary: "-".to_owned(),
        downloads_placeholder: "Pair a helper to see downloads".to_owned(),
        download_rows: Vec::new(),
        activity_placeholder: "Pair a helper to see media activity".to_owned(),
        activity_rows: Vec::new(),
        upcoming_placeholder: "Pair a helper to see upcoming media".to_owned(),
        upcoming_rows: Vec::new(),
        activity_items: Vec::new(),
        upcoming_items: Vec::new(),
        footer: "Up –  ·  Containers –  ·  Load –".to_owned(),
        has_helper: false,
        gpu: None,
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
        None => ("-".to_owned(), Vec::new()),
    };

    let downloads_freshness = input.data.downloads_freshness(input.now, connected);
    let (downloads_summary, downloads_placeholder, download_rows) = downloads_section(
        input.data,
        downloads_freshness,
        connected,
        modules.iter().any(|module| module == "downloads"),
    );
    let media_module = modules.iter().any(|module| module == "media_library");
    let activity_freshness = input.data.activity_freshness(input.now, connected);
    let (activity_placeholder, activity_rows) = media_section(
        input.data,
        false,
        activity_freshness,
        connected,
        media_module,
        input.now_wall,
        "Waiting for media activity.",
        "Media library is not available on this helper.",
        "Media activity is old.",
        "Media activity needs a helper connection.",
        "No recent media activity.",
    );
    let upcoming_freshness = input.data.upcoming_freshness(input.now, connected);
    let (upcoming_placeholder, upcoming_rows) = media_section(
        input.data,
        true,
        upcoming_freshness,
        connected,
        media_module,
        input.now_wall,
        "Waiting for upcoming media.",
        "Media library is not available on this helper.",
        "Upcoming media is old.",
        "Upcoming media needs a helper connection.",
        "Nothing upcoming.",
    );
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
        downloads_summary,
        downloads_placeholder,
        download_rows,
        activity_placeholder,
        activity_rows,
        upcoming_placeholder,
        upcoming_rows,
        activity_items: items(input.data.activity()),
        upcoming_items: items(input.data.upcoming()),
        footer,
        has_helper: true,
        gpu: system.and_then(|data| data.gpu.clone()),
    }
}

fn items(data: Option<&MediaItemsData>) -> Vec<MediaItemRow> {
    data.map(|data| data.items.clone()).unwrap_or_default()
}

fn section_placeholder(
    freshness: Freshness,
    connected: bool,
    has_module: bool,
    waiting: &str,
    missing: &str,
    stale: &str,
    disconnected: &str,
) -> String {
    if !connected {
        return disconnected.to_owned();
    }
    match freshness {
        Freshness::Fresh => String::new(),
        Freshness::Stale => stale.to_owned(),
        Freshness::Missing if has_module => waiting.to_owned(),
        Freshness::Missing => missing.to_owned(),
    }
}

fn downloads_section(
    server: &ServerData,
    freshness: Freshness,
    connected: bool,
    has_module: bool,
) -> (String, String, Vec<DownloadViewRow>) {
    let placeholder = section_placeholder(
        freshness,
        connected,
        has_module,
        "Waiting for downloads.",
        "Downloads are not available on this helper.",
        "Downloads figures are old.",
        "Downloads need a helper connection.",
    );
    if freshness != Freshness::Fresh || !connected {
        return ("-".to_owned(), placeholder, Vec::new());
    }
    let Some(data) = server.downloads() else {
        return (
            "-".to_owned(),
            "Waiting for downloads.".to_owned(),
            Vec::new(),
        );
    };
    if !data.configured {
        let detail = match data.error.as_deref() {
            Some("unconfigured") | None => {
                "qBittorrent is not configured on this helper.".to_owned()
            }
            Some(error) => format!("qBittorrent: {error}"),
        };
        return ("-".to_owned(), detail, Vec::new());
    }
    let summary = format!(
        "{} down  \u{00b7}  {} up",
        format_rate(Some(data.down_bps)),
        format_rate(Some(data.up_bps))
    );
    let rows: Vec<DownloadViewRow> = data
        .active
        .iter()
        .take(MAX_ACTIVE_DOWNLOADS)
        .map(|row| DownloadViewRow {
            name: row.name.clone(),
            detail: row.detail_text(),
            progress: fraction(row.progress),
            bad: row.bad(),
            state: row.state.clone(),
            down_bps: row.down_bps,
            eta_sec: row.eta_sec,
        })
        .collect();
    let placeholder = if rows.is_empty() {
        data.error.as_deref().map_or_else(
            || "No active downloads.".to_owned(),
            |error| format!("qBittorrent: {error}"),
        )
    } else {
        String::new()
    };
    (summary, placeholder, rows)
}

fn media_source_label(source: &str) -> String {
    match source {
        "sonarr" => "Sonarr".to_owned(),
        "radarr" => "Radarr".to_owned(),
        "mediarium" => "Mediarium".to_owned(),
        other => other.to_owned(),
    }
}

fn media_kind_label(kind: &str) -> String {
    match kind {
        "tv" => "TV".to_owned(),
        "movie" => "Movie".to_owned(),
        _ => String::new(),
    }
}

#[allow(clippy::too_many_arguments)]
fn media_section(
    server: &ServerData,
    upcoming: bool,
    freshness: Freshness,
    connected: bool,
    has_module: bool,
    now_wall: Timestamp,
    waiting: &str,
    missing: &str,
    stale: &str,
    disconnected: &str,
    empty: &str,
) -> (String, Vec<MediaViewRow>) {
    let placeholder = section_placeholder(
        freshness,
        connected,
        has_module,
        waiting,
        missing,
        stale,
        disconnected,
    );
    if freshness != Freshness::Fresh || !connected {
        return (placeholder, Vec::new());
    }
    let data = if upcoming {
        server.upcoming()
    } else {
        server.activity()
    };
    let Some(data) = data else {
        return (waiting.to_owned(), Vec::new());
    };
    let rows: Vec<MediaViewRow> = data
        .items
        .iter()
        .take(MAX_MEDIA_ROWS)
        .map(|item| {
            let bad =
                item.kind.eq_ignore_ascii_case("err") || item.source.eq_ignore_ascii_case("err");
            let mut parts = Vec::new();
            if !item.sub.is_empty() {
                parts.push(item.sub.clone());
            }
            if bad {
                parts.push("Unreadable".to_owned());
            } else {
                let kind = media_kind_label(&item.kind);
                if !kind.is_empty() {
                    parts.push(kind);
                }
                let source = media_source_label(&item.source);
                if !source.is_empty() {
                    parts.push(source);
                }
            }
            if let Some(at) = item.at {
                parts.push(when_text(at, now_wall));
            }
            let detail = if parts.is_empty() {
                "No details".to_owned()
            } else {
                parts.join(" \u{00b7} ")
            };
            MediaViewRow {
                title: item.title.clone(),
                detail,
                bad,
            }
        })
        .collect();
    let placeholder = if rows.is_empty() {
        data.error.as_deref().map_or_else(
            || empty.to_owned(),
            |error| format!("Media library: {error}"),
        )
    } else {
        String::new()
    };
    (placeholder, rows)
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

/// Formats a remaining-seconds ETA for downloads.
pub fn format_eta(seconds: u64) -> String {
    format_age(Duration::from_secs(seconds))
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

    #[test]
    fn oversize_cover_is_rejected_before_decoding() {
        let big = "A".repeat(MAX_COVER_BASE64_LEN + 4);
        let cover = parse_media_cover(&json!({"trackId": "t", "jpeg": big})).unwrap();
        assert!(cover.jpeg.is_none());
        let ok = parse_media_cover(&json!({"trackId": "t", "jpeg": "AAAA"})).unwrap();
        assert!(ok.jpeg.is_some());
    }

    #[test]
    fn media_parses_full_and_empty_values() {
        let full = parse_media(&json!({
            "source": "Spotify", "title": "Song", "artist": "Artist", "album": "Album",
            "playing": true, "positionMs": 61000, "durationMs": 215000,
            "volume": 1.4, "muted": false, "trackId": "abc"
        }));
        assert_eq!(full.title.as_deref(), Some("Song"));
        assert!(full.playing);
        assert_eq!(full.position_ms, Some(61000));
        assert_eq!(full.volume, Some(1.0));
        assert_eq!(full.track_id.as_deref(), Some("abc"));

        let empty = parse_media(&json!({
            "source": null, "title": null, "artist": null, "album": null, "playing": false,
            "positionMs": null, "durationMs": null, "volume": 0.3, "muted": true, "trackId": null
        }));
        assert!(empty.title.is_none());
        assert!(empty.muted);
        assert_eq!(empty.volume, Some(0.3));
        assert_eq!(parse_media(&json!("nope")), MediaData::default());
    }

    #[test]
    fn media_position_advances_only_while_playing() {
        let start = Instant::now();
        let mut state = MediaState {
            data: MediaData {
                playing: true,
                position_ms: Some(1000),
                duration_ms: Some(5000),
                ..MediaData::default()
            },
            age_ms: 200,
            received_at: start,
            cover: None,
            levels: Vec::new(),
        };
        let later = start + Duration::from_millis(1800);
        assert_eq!(state.position_at(later), Some(3000));
        assert_eq!(
            state.position_at(start + Duration::from_secs(60)),
            Some(5000)
        );
        state.data.playing = false;
        assert_eq!(state.position_at(later), Some(1000));
    }

    #[test]
    fn media_update_is_kept_while_fresh() {
        let now = Instant::now();
        let mut data = ServerData::default();
        assert!(data.apply_update("media", &json!({"title": "Song"}), 0, 5000, now));
        assert!(data.media(now, true).is_some());
        assert!(data.media(now, false).is_none());
        assert!(data.media(now + Duration::from_secs(6), true).is_none());
    }

    #[test]
    fn system_reads_gpu_object() {
        let mut value = system_value();
        value["gpu"] = json!({"name": "RTX", "percent": 12.0, "temperatureC": 48.0,
            "vramUsedBytes": 2u64, "vramTotalBytes": 8u64});
        let gpu = parse_system(&value).gpu.unwrap();
        assert_eq!(gpu.name.as_deref(), Some("RTX"));
        assert_eq!(gpu.percent, Some(12.0));
        assert_eq!(gpu.vram_total, Some(8));
        value["gpu"] = Value::Null;
        assert!(parse_system(&value).gpu.is_none());
    }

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
            now_wall: Timestamp::now(),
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
            now_wall: Timestamp::now(),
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
            now_wall: Timestamp::now(),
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
            now_wall: Timestamp::now(),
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
        assert_eq!(format_rate(None), "\u{2013}");
        assert_eq!(format_rate(Some(0)), "0 B/s");
        assert_eq!(format_rate(Some(1536)), "1.5 KB/s");
        assert_eq!(format_rate(Some(1_073_741_824)), "1.0 GB/s");
        assert_eq!(format_uptime(None), "\u{2013}");
        assert_eq!(format_uptime(Some(90.0)), "1m");
        assert_eq!(format_uptime(Some(90061.0)), "1d 1h");
        assert_eq!(format_age(Duration::from_secs(65)), "1m");
        assert_eq!(format_eta(0), "0s");
        assert_eq!(format_eta(59), "59s");
        assert_eq!(format_eta(60), "1m");
        assert_eq!(format_eta(3600), "1h");
    }

    fn wall(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn downloads_value() -> Value {
        json!({
            "configured": true,
            "downBps": 1_048_576u64,
            "upBps": 2048u64,
            "active": [
                {
                    "name": "fast.mkv",
                    "progress": 0.75,
                    "downBps": 2_097_152u64,
                    "etaSec": 120,
                    "state": "downloading"
                },
                {
                    "name": "broken.zip",
                    "progress": 0.5,
                    "downBps": 0,
                    "etaSec": null,
                    "state": "error"
                }
            ],
            "error": null
        })
    }

    fn activity_value() -> Value {
        json!({
            "items": [
                {
                    "title": "Show A",
                    "sub": "S01E02",
                    "at": 1_800_000_000_000u64,
                    "kind": "tv",
                    "source": "sonarr"
                },
                {
                    "title": "Movie B",
                    "sub": "2024",
                    "at": null,
                    "kind": "movie",
                    "source": "radarr"
                },
                {
                    "title": "Broken",
                    "sub": "",
                    "at": null,
                    "kind": "err",
                    "source": "radarr"
                }
            ],
            "error": null
        })
    }

    fn upcoming_value() -> Value {
        json!({
            "items": [{
                "title": "Future",
                "sub": "S02E01",
                "at": 1_800_003_600_000u64,
                "kind": "tv",
                "source": "sonarr"
            }],
            "error": null
        })
    }

    fn connected_modules(modules: &[&str]) -> ConnectionState {
        ConnectionState::Connected {
            protocol: 1,
            version: "0.1.0".to_owned(),
            modules: modules.iter().map(|module| (*module).to_owned()).collect(),
        }
    }

    #[test]
    fn parses_claude_usage_topic_and_clamps_windows() {
        let now_ms = 1_800_000_000_000u64;
        let value = json!({
            "label": "server",
            "at": now_ms,
            "fiveHour": {"pct": 23.56, "resetsAt": now_ms + 3_600_000u64},
            "weekly": {"pct": 140.0, "resetsAt": now_ms + 86_400_000u64}
        });
        let claude = parse_ai_claude(&value).unwrap();
        assert_eq!(claude.name, "Claude Code");
        assert_eq!(
            claude.at,
            Timestamp::from_millisecond(now_ms as i64).unwrap()
        );
        assert_eq!(claude.meters[0].label, "5-hour");
        assert_eq!(claude.meters[0].pct, 23.56);
        assert_eq!(
            claude.meters[0].resets_at,
            Some(Timestamp::from_millisecond((now_ms + 3_600_000) as i64).unwrap())
        );
        assert_eq!(claude.meters[1].pct, 100.0);

        let minimal = parse_ai_claude(&json!({
            "at": now_ms,
            "fiveHour": null,
            "weekly": {"pct": -5, "resetsAt": 1}
        }))
        .unwrap();
        assert_eq!(minimal.meters.len(), 1);
        assert_eq!(minimal.meters[0].label, "Weekly");
        assert_eq!(minimal.meters[0].pct, 0.0);
        assert!(
            parse_ai_claude(&json!({"at": now_ms, "fiveHour": null, "weekly": null})).is_none()
        );
        assert!(parse_ai_claude(&json!({"fiveHour": {"pct": 5, "resetsAt": 1}})).is_none());
        assert!(parse_ai_claude(&json!("nope")).is_none());
        let partial = parse_ai_claude(&json!({
            "at": now_ms,
            "fiveHour": {"pct": 5},
            "weekly": {"pct": 10, "resetsAt": 1}
        }))
        .unwrap();
        assert_eq!(partial.meters.len(), 1);
    }

    #[test]
    fn parses_ai_activity_defensively() {
        let day = json!([1, 2, 3, 4]);
        let days = vec![day.clone(); 7];
        let good = json!({
            "day": "2026-12-29",
            "tools": [
                {"id": "codex", "days": days}, {"id": "claude", "days": days},
                {"id": "new-tool", "days": days}, {"id": "claude", "days": [day]},
            ],
            "models": [{"id": "claude-opus-5-6", "written": 9}, {"id": 3}],
        });
        let activity = parse_ai_activity(&good).unwrap();
        let ids: Vec<ProviderId> = activity.tools.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, [ProviderId::Claude, ProviderId::Codex]);
        assert_eq!(activity.tools[0].1[6].sessions, 4);
        assert_eq!(activity.models, [("claude-opus-5-6".to_owned(), 9)]);
        for bad in [
            json!(null),
            json!({"day": "soon", "tools": good["tools"]}),
            json!({"day": "2026-12-29", "tools": []}),
            json!({"day": "2026-12-29", "tools": [{"id": "claude", "days": [[1, -2, 3, 4]]}]}),
        ] {
            assert!(parse_ai_activity(&bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn parses_codex_usage_topic_defensively() {
        let at = 1_800_000_000_000u64;
        let codex = parse_ai_codex(&json!({
            "label": "Codex",
            "at": at,
            "meters": [
                {"minutes": 10_080, "pct": 180.0},
                {"minutes": 0, "pct": 1},
                {"pct": 1},
                {"minutes": 1440},
                "junk",
                {"minutes": 300, "pct": 23.5, "resetsAt": at + 1000}
            ]
        }))
        .unwrap();
        assert_eq!(codex.id, ProviderId::Codex);
        let labels: Vec<&str> = codex.meters.iter().map(|m| m.label.as_str()).collect();
        assert_eq!(labels, ["5-hour", "Weekly"]);
        assert_eq!(codex.meters[0].pct, 23.5);
        assert!(codex.meters[0].resets_at.is_some());
        assert_eq!(codex.meters[1].pct, 100.0);
        assert!(codex.meters[1].resets_at.is_none());
        assert!(parse_ai_codex(&json!({"at": at, "meters": []})).is_none());
        assert!(parse_ai_codex(&json!({"at": at, "meters": [{"minutes": 300}]})).is_none());
        assert!(parse_ai_codex(&json!({"meters": [{"minutes": 300, "pct": 1}]})).is_none());
        assert!(parse_ai_codex(&json!({"at": at})).is_none());
        assert!(parse_ai_codex(&json!(3)).is_none());
    }

    #[test]
    fn window_labels_follow_the_length() {
        for (minutes, label) in [
            (300, "5-hour"),
            (1440, "Daily"),
            (10_080, "Weekly"),
            (43_200, "Monthly"),
            (60, "1-hour"),
            (720, "12-hour"),
            (4320, "3-day"),
            (10, "1-hour"),
        ] {
            assert_eq!(window_label(minutes), label, "{minutes}");
        }
    }

    #[test]
    fn parses_helper_work_topic_with_adopted_wording() {
        let value = json!({
            "sessions": [
                {"title": "Fix CI", "tool": "claude", "status": "busy", "since": 1000},
                {"title": "", "project": "Site", "state": "waiting"},
                "bad"
            ],
            "github": {
                "reviewRequests": [
                    {"title": "Add", "repo": "phonebox", "number": 12, "ci": "pass"},
                    {"title": "Two", "repo": "glance", "number": 13, "ci": "fail"},
                    {"title": "Three", "repo": "glance", "number": 14, "ci": "pending"},
                    {"title": "Four", "repo": "glance", "number": 15, "ci": "none"}
                ],
                "myPrs": [
                    {"title": "Mine", "repo": "glance", "number": 1, "review": "changes", "ci": "pass"},
                    {"title": "Mine2", "repo": "glance", "number": 2, "review": "approved", "ci": ""},
                    {"title": "Mine3", "repo": "glance", "number": 3, "review": "pending", "ci": "other"}
                ],
                "error": null
            }
        });
        let work = parse_helper_work(&value);
        assert_eq!(work.sessions.len(), 2);
        assert_eq!(work.sessions[0].title, "Fix CI");
        assert_eq!(work.sessions[0].tool, "claude");
        assert_eq!(work.sessions[0].status, "busy");
        assert_eq!(
            work.sessions[0].since,
            Some(Timestamp::from_millisecond(1000).unwrap())
        );
        assert_eq!(work.sessions[1].title, "Session");
        assert_eq!(work.sessions[1].tool, "claude");
        assert_eq!(work.sessions[1].status, "waiting");
        assert!(work.sessions[1].since.is_none());

        let github = work.github.unwrap();
        let ci: Vec<&str> = github
            .review_requests
            .iter()
            .map(|request| request.ci.as_str())
            .collect();
        assert_eq!(ci, vec!["SUCCESS", "FAILURE", "PENDING", ""]);
        assert_eq!(github.review_requests[0].title, "Add");
        assert_eq!(github.review_requests[0].repo, "phonebox");
        assert_eq!(github.review_requests[0].number, 12);
        let reviews: Vec<&str> = github
            .my_prs
            .iter()
            .map(|pull| pull.review.as_str())
            .collect();
        assert_eq!(reviews, vec!["CHANGES_REQUESTED", "APPROVED", "PENDING"]);
        assert_eq!(github.my_prs[0].ci, "SUCCESS");
        assert_eq!(github.my_prs[1].ci, "");
        assert_eq!(github.my_prs[2].ci, "OTHER");
        assert!(github.error.is_none());

        let with_error = parse_helper_work(&json!({
            "sessions": [],
            "github": {"reviewRequests": [], "myPrs": [], "error": "Token rejected"}
        }));
        assert_eq!(
            with_error.github.unwrap().error.as_deref(),
            Some("Token rejected")
        );
        assert_eq!(parse_helper_work(&json!("nope")), WorkData::default());
        assert!(parse_helper_work(&json!({"sessions": []})).github.is_none());
    }

    #[test]
    fn helper_adapters_map_every_wording() {
        for (input, expected) in [
            ("pass", "SUCCESS"),
            ("fail", "FAILURE"),
            ("pending", "PENDING"),
            ("none", ""),
            ("", ""),
            ("success", "SUCCESS"),
            ("failure", "FAILURE"),
            ("error", "FAILURE"),
            ("expected", "PENDING"),
            ("odd", "ODD"),
        ] {
            assert_eq!(helper_ci(Some(&json!(input))), expected, "ci {input}");
        }
        assert_eq!(helper_ci(None), "");
        for (input, expected) in [
            ("approved", "APPROVED"),
            ("approve", "APPROVED"),
            ("changes", "CHANGES_REQUESTED"),
            ("changes_requested", "CHANGES_REQUESTED"),
            ("changes-requested", "CHANGES_REQUESTED"),
            ("pending", "PENDING"),
            ("review_required", "PENDING"),
            ("review-required", "PENDING"),
            ("", "PENDING"),
            ("odd", "ODD"),
        ] {
            assert_eq!(
                helper_review(Some(&json!(input))),
                expected,
                "review {input}"
            );
        }
        assert_eq!(helper_review(None), "PENDING");
        for (input, expected) in [
            ("ok", "success"),
            ("success", "success"),
            ("failed", "failure"),
            ("failure", "failure"),
            ("running", "running"),
            ("pending", "running"),
            ("none", "none"),
            ("", "none"),
            ("timed_out", "timed_out"),
            ("cancelled", "cancelled"),
            ("other", "other"),
        ] {
            assert_eq!(
                helper_deploy(Some(&json!(input))),
                expected,
                "deploy {input}"
            );
        }
        assert_eq!(helper_deploy(None), "none");
    }

    #[test]
    fn parses_helper_ship_topic_and_caps_lists() {
        let mut shipped: Vec<Value> = (0..12)
            .map(|index| {
                let deploy = ["ok", "running", "failed", "none"][index % 4];
                json!({
                    "title": format!("PR {index}"),
                    "repo": "glance",
                    "number": index,
                    "at": 1_000 + index as u64,
                    "deploy": deploy
                })
            })
            .collect();
        shipped.push(json!({"title": "no date"}));
        let failed: Vec<Value> = (0..12)
            .map(|index| {
                json!({
                    "name": format!("Run {index}"),
                    "repo": "glance",
                    "branch": "main",
                    "at": 2_000 + index as u64
                })
            })
            .collect();
        let ship = parse_helper_ship(&json!({
            "shipped": shipped,
            "failed": failed,
            "error": "token rejected"
        }));
        assert_eq!(ship.shipped.len(), MAX_WORK_ROWS);
        assert_eq!(ship.failed.len(), MAX_WORK_ROWS);
        assert_eq!(ship.shipped[0].deploy, "success");
        assert_eq!(ship.shipped[1].deploy, "running");
        assert_eq!(ship.shipped[2].deploy, "failure");
        assert_eq!(ship.shipped[3].deploy, "none");
        assert_eq!(ship.shipped[0].title, "PR 0");
        assert_eq!(
            ship.shipped[0].at,
            Timestamp::from_millisecond(1000).unwrap()
        );
        assert_eq!(ship.failed[0].name, "Run 0");
        assert_eq!(ship.failed[0].branch, "main");
        assert_eq!(ship.error.as_deref(), Some("token rejected"));
        assert_eq!(parse_helper_ship(&json!("nope")), ShipData::default());

        let sparse = parse_helper_ship(&json!({
            "shipped": [{"at": 1}],
            "failed": [{"at": 2}]
        }));
        assert_eq!(sparse.shipped[0].title, "Pull request");
        assert_eq!(sparse.shipped[0].repo, "repo");
        assert_eq!(sparse.shipped[0].deploy, "none");
        assert_eq!(sparse.failed[0].name, "Workflow");
        assert_eq!(sparse.failed[0].repo, "repo");
        assert_eq!(sparse.failed[0].branch, "main");
        assert!(sparse.error.is_none());
    }

    #[test]
    fn parses_downloads_topic_with_clamping_and_bounds() {
        let active: Vec<Value> = (0..8)
            .map(|index| {
                json!({
                    "name": format!("t{index}"),
                    "progress": if index == 1 { -0.5 } else { 1.5 },
                    "downBps": (index * 1000) as u64,
                    "etaSec": if index == 0 { json!(-5) } else { json!(60) },
                    "state": if index == 2 { "missingFiles" } else { "stalledDL" }
                })
            })
            .collect();
        let data = parse_downloads(&json!({
            "configured": true,
            "downBps": 10_000,
            "upBps": 2_000,
            "active": active,
            "error": null
        }));
        assert!(data.configured);
        assert_eq!(data.active.len(), MAX_ACTIVE_DOWNLOADS);
        assert_eq!(data.down_bps, 10_000);
        assert_eq!(data.up_bps, 2_000);
        assert_eq!(data.active[0].name, "t0");
        assert_eq!(data.active[0].progress, 1.0);
        assert_eq!(data.active[0].eta_sec, None);
        assert_eq!(data.active[1].progress, 0.0);
        assert_eq!(data.active[1].eta_sec, Some(60));
        assert_eq!(data.active[1].down_bps, 1000);
        assert!(!data.active[0].bad());
        assert!(data.active[2].bad());
        assert_eq!(data.active[0].detail_text(), "100% \u{00b7} stalledDL");
        assert_eq!(
            data.active[1].detail_text(),
            "0% \u{00b7} stalledDL \u{00b7} 1000 B/s \u{00b7} 1m"
        );

        let empty = parse_downloads(&json!({"configured": false, "error": "unconfigured"}));
        assert!(!empty.configured);
        assert_eq!(empty.error.as_deref(), Some("unconfigured"));
        assert_eq!(parse_downloads(&json!([])), DownloadsData::default());

        let sparse = parse_downloads(&json!({
            "active": [{"progress": 0.25}]
        }));
        assert!(!sparse.configured);
        assert_eq!(sparse.active[0].name, "download");
        assert_eq!(sparse.active[0].state, "unknown");
        assert!(!sparse.active[0].bad());
        assert_eq!(sparse.active[0].detail_text(), "25% \u{00b7} unknown");
    }

    #[test]
    fn parses_media_items_topic_and_bounds() {
        let items: Vec<Value> = (0..MAX_MEDIA_ITEMS + 4)
            .map(|index| {
                json!({
                    "title": format!("T{index}"),
                    "sub": "S01E01",
                    "anime": index == 1,
                    "premiere": index == 1,
                    "at": 1_000 + index as u64,
                    "kind": if index == 0 { "ERR" } else { "TV" },
                    "source": if index == 0 { "Sonarr" } else { "Radarr" }
                })
            })
            .collect();
        let data = parse_media_items(&json!({
            "items": items,
            "error": "sonarr unavailable"
        }));
        assert_eq!(data.items.len(), MAX_MEDIA_ITEMS);
        assert_eq!(data.items[0].kind, "err");
        assert_eq!(data.items[0].source, "sonarr");
        assert_eq!(data.items[1].kind, "tv");
        assert!(data.items[1].anime && data.items[1].premiere);
        assert!(!data.items[2].anime && !data.items[2].premiere);
        assert_eq!(data.items[1].source, "radarr");
        assert_eq!(
            data.items[0].at,
            Some(Timestamp::from_millisecond(1000).unwrap())
        );
        assert_eq!(data.error.as_deref(), Some("sonarr unavailable"));

        let sparse = parse_media_items(&json!({"items": [{"at": null}, "bad"]}));
        assert_eq!(sparse.items.len(), 1);
        assert_eq!(sparse.items[0].title, "Untitled");
        assert_eq!(sparse.items[0].sub, "");
        assert_eq!(sparse.items[0].kind, "tv");
        assert_eq!(sparse.items[0].source, "");
        assert!(sparse.items[0].at.is_none());
        assert_eq!(parse_media_items(&json!(null)), MediaItemsData::default());
        let bad_at = parse_media_items(&json!({"items": [{"at": "soon"}]}));
        assert!(bad_at.items[0].at.is_none());
    }

    #[test]
    fn server_sections_render_fresh_helper_topics() {
        let now = Instant::now();
        let now_wall = Timestamp::from_millisecond(1_800_000_000_000).unwrap();
        let mut data = ServerData::default();
        data.apply_update("downloads", &downloads_value(), 0, 20_000, now);
        data.apply_update("activity", &activity_value(), 0, 90_000, now);
        data.apply_update("upcoming", &upcoming_value(), 0, 90_000, now);
        let connection = connected_modules(&["downloads", "media_library"]);
        let view = server_view(ServerViewInput {
            name: Some("Home server"),
            index: 0,
            count: 1,
            connection: Some(&connection),
            data: &data,
            now,
            now_wall,
        });

        assert_eq!(
            view.downloads_summary,
            "1.0 MB/s down  \u{00b7}  2.0 KB/s up"
        );
        assert!(view.downloads_placeholder.is_empty());
        assert_eq!(view.download_rows.len(), 2);
        assert_eq!(view.download_rows[0].name, "fast.mkv");
        assert_eq!(
            view.download_rows[0].detail,
            "75% \u{00b7} downloading \u{00b7} 2.0 MB/s \u{00b7} 2m"
        );
        assert!((view.download_rows[0].progress - 0.75).abs() < 1e-6);
        assert!(!view.download_rows[0].bad);
        assert!(view.download_rows[1].bad);
        assert_eq!(view.download_rows[1].detail, "50% \u{00b7} error");

        assert!(view.activity_placeholder.is_empty());
        assert_eq!(view.activity_rows.len(), 3);
        assert_eq!(view.activity_rows[0].title, "Show A");
        assert_eq!(
            view.activity_rows[0].detail,
            "S01E02 \u{00b7} TV \u{00b7} Sonarr \u{00b7} Fri 01:45 PM"
        );
        assert!(!view.activity_rows[0].bad);
        assert_eq!(
            view.activity_rows[1].detail,
            "2024 \u{00b7} Movie \u{00b7} Radarr"
        );
        assert!(!view.activity_rows[1].bad);
        assert_eq!(view.activity_rows[2].title, "Broken");
        assert_eq!(view.activity_rows[2].detail, "Unreadable");
        assert!(view.activity_rows[2].bad);

        assert!(view.upcoming_placeholder.is_empty());
        assert_eq!(view.upcoming_rows.len(), 1);
        assert_eq!(view.upcoming_rows[0].title, "Future");
        assert_eq!(
            view.upcoming_rows[0].detail,
            "S02E01 \u{00b7} TV \u{00b7} Sonarr \u{00b7} Fri 02:45 PM"
        );
        assert!(!view.upcoming_rows[0].bad);
    }

    #[test]
    fn server_sections_hide_stale_missing_and_disconnected_rows() {
        let now = Instant::now();
        let mut data = ServerData::default();
        data.apply_update("downloads", &downloads_value(), 0, 1_000, now);
        data.apply_update("activity", &activity_value(), 0, 1_000, now);
        data.apply_update("upcoming", &upcoming_value(), 0, 1_000, now);
        let connection = connected_modules(&["downloads", "media_library"]);
        let later = now + Duration::from_millis(2_000);
        let stale = server_view(ServerViewInput {
            name: Some("Home server"),
            index: 0,
            count: 1,
            connection: Some(&connection),
            data: &data,
            now: later,
            now_wall: wall("2026-12-19T12:00:00Z"),
        });
        assert_eq!(stale.downloads_summary, "-");
        assert!(stale.download_rows.is_empty());
        assert_eq!(stale.downloads_placeholder, "Downloads figures are old.");
        assert!(stale.activity_rows.is_empty());
        assert_eq!(stale.activity_placeholder, "Media activity is old.");
        assert!(stale.upcoming_rows.is_empty());
        assert_eq!(stale.upcoming_placeholder, "Upcoming media is old.");

        let offline = ConnectionState::Offline {
            message: "Reconnecting.".to_owned(),
        };
        let disconnected = server_view(ServerViewInput {
            name: Some("Home server"),
            index: 0,
            count: 1,
            connection: Some(&offline),
            data: &data,
            now,
            now_wall: wall("2026-12-19T12:00:00Z"),
        });
        assert!(disconnected.download_rows.is_empty());
        assert!(disconnected.activity_rows.is_empty());
        assert!(disconnected.upcoming_rows.is_empty());
        assert_eq!(
            disconnected.downloads_placeholder,
            "Downloads need a helper connection."
        );
        assert_eq!(
            disconnected.activity_placeholder,
            "Media activity needs a helper connection."
        );
        assert_eq!(
            disconnected.upcoming_placeholder,
            "Upcoming media needs a helper connection."
        );

        let empty = ServerData::default();
        let no_modules = server_view(ServerViewInput {
            name: Some("Home server"),
            index: 0,
            count: 1,
            connection: Some(&connected_modules(&[])),
            data: &empty,
            now,
            now_wall: wall("2026-12-19T12:00:00Z"),
        });
        assert_eq!(
            no_modules.downloads_placeholder,
            "Downloads are not available on this helper."
        );
        assert_eq!(
            no_modules.activity_placeholder,
            "Media library is not available on this helper."
        );
        assert_eq!(
            no_modules.upcoming_placeholder,
            "Media library is not available on this helper."
        );

        let waiting = server_view(ServerViewInput {
            name: Some("Home server"),
            index: 0,
            count: 1,
            connection: Some(&connected_modules(&["downloads", "media_library"])),
            data: &empty,
            now,
            now_wall: wall("2026-12-19T12:00:00Z"),
        });
        assert_eq!(waiting.downloads_placeholder, "Waiting for downloads.");
        assert_eq!(waiting.activity_placeholder, "Waiting for media activity.");
        assert_eq!(waiting.upcoming_placeholder, "Waiting for upcoming media.");
        assert_eq!(waiting.downloads_summary, "-");
        assert!(waiting.download_rows.is_empty());
        assert!(waiting.activity_rows.is_empty());
        assert!(waiting.upcoming_rows.is_empty());
    }

    #[test]
    fn server_sections_show_errors_and_empty_states() {
        let now = Instant::now();
        let now_wall = wall("2026-12-19T12:00:00Z");
        let connection = connected_modules(&["downloads", "media_library"]);
        let view = |data: &ServerData| {
            server_view(ServerViewInput {
                name: Some("Home server"),
                index: 0,
                count: 1,
                connection: Some(&connection),
                data,
                now,
                now_wall,
            })
        };

        let mut data = ServerData::default();
        data.apply_update(
            "downloads",
            &json!({"configured": false, "downBps": 0, "upBps": 0, "active": [], "error": "unconfigured"}),
            0,
            20_000,
            now,
        );
        let unconfigured = view(&data);
        assert_eq!(
            unconfigured.downloads_placeholder,
            "qBittorrent is not configured on this helper."
        );
        assert_eq!(unconfigured.downloads_summary, "-");

        data.apply_update(
            "downloads",
            &json!({"configured": false, "active": [], "error": "login failed"}),
            0,
            20_000,
            now,
        );
        assert_eq!(
            view(&data).downloads_placeholder,
            "qBittorrent: login failed"
        );

        data.apply_update(
            "downloads",
            &json!({"configured": true, "downBps": 0, "upBps": 0, "active": [], "error": null}),
            0,
            20_000,
            now,
        );
        let idle = view(&data);
        assert_eq!(idle.downloads_summary, "0 B/s down  \u{00b7}  0 B/s up");
        assert_eq!(idle.downloads_placeholder, "No active downloads.");

        data.apply_update(
            "downloads",
            &json!({"configured": true, "active": [], "error": "unavailable"}),
            0,
            20_000,
            now,
        );
        assert_eq!(
            view(&data).downloads_placeholder,
            "qBittorrent: unavailable"
        );

        data.apply_update(
            "downloads",
            &json!({
                "configured": true,
                "active": [{
                    "name": "file.iso",
                    "progress": 0.5,
                    "downBps": 100,
                    "etaSec": null,
                    "state": "downloading"
                }],
                "error": "unavailable"
            }),
            0,
            20_000,
            now,
        );
        let with_rows = view(&data);
        assert!(with_rows.downloads_placeholder.is_empty());
        assert_eq!(with_rows.download_rows.len(), 1);

        data.apply_update(
            "activity",
            &json!({"items": [], "error": null}),
            0,
            90_000,
            now,
        );
        data.apply_update(
            "upcoming",
            &json!({"items": [], "error": null}),
            0,
            90_000,
            now,
        );
        let empty = view(&data);
        assert_eq!(empty.activity_placeholder, "No recent media activity.");
        assert_eq!(empty.upcoming_placeholder, "Nothing upcoming.");

        data.apply_update(
            "activity",
            &json!({"items": [], "error": "radarr unavailable"}),
            0,
            90_000,
            now,
        );
        data.apply_update(
            "upcoming",
            &json!({"items": [], "error": "sonarr unavailable"}),
            0,
            90_000,
            now,
        );
        let failed = view(&data);
        assert_eq!(
            failed.activity_placeholder,
            "Media library: radarr unavailable"
        );
        assert_eq!(
            failed.upcoming_placeholder,
            "Media library: sonarr unavailable"
        );

        data.apply_update("activity", &activity_value(), 0, 90_000, now);
        let rows_with_error = {
            let mut value = activity_value();
            value["error"] = json!("partial failure");
            data.apply_update("activity", &value, 0, 90_000, now);
            view(&data)
        };
        assert!(rows_with_error.activity_placeholder.is_empty());
        assert_eq!(rows_with_error.activity_rows.len(), 3);
    }

    #[test]
    fn media_levels_only_shape_their_own_track() {
        let now = Instant::now();
        let mut data = ServerData::default();
        let mut bins = vec![Value::Null; crate::ridge::BINS];
        bins[3] = json!(40);
        bins[4] = json!(900);
        let levels = json!({"track": "a", "title": "One", "bins": bins});
        assert!(data.apply_update("media.levels", &levels, 0, 600_000, now));
        data.apply_update(
            "media",
            &json!({"title": "One", "playing": true}),
            0,
            5000,
            now,
        );
        let media = data.media(now, true).unwrap();
        assert_eq!(media.levels[2..5], [None, Some(40), Some(100)]);
        data.apply_update(
            "media",
            &json!({"title": "Two", "playing": true}),
            0,
            5000,
            now,
        );
        assert!(data.media(now, true).unwrap().levels.is_empty());
        assert!(parse_media_levels(&json!({"title": "One", "bins": [1]})).is_none());
    }

    #[test]
    fn opencode_windows_become_a_provider() {
        let now = Instant::now();
        let mut data = ServerData::default();
        let value = json!({"label": "OpenCode Go", "at": 1_800_000_000_000u64, "meters": [
            {"minutes": 43_200, "pct": 100.0, "resetsAt": null, "limited": true},
            {"minutes": 300, "pct": 12.3, "resetsAt": 1_800_003_600_000u64, "limited": false},
            {"minutes": 10_080, "pct": 40.0, "resetsAt": 1_800_086_400_000u64},
        ]});
        assert!(data.apply_update("ai.opencode", &value, 0, 600_000, now));
        let usage = data.usage(now, true);
        assert_eq!(usage[0].id, ProviderId::OpenCodeGo);
        let meters: Vec<(&str, bool)> = usage[0]
            .meters
            .iter()
            .map(|meter| (meter.label.as_str(), meter.limited))
            .collect();
        assert_eq!(
            meters,
            [("5-hour", false), ("Weekly", false), ("Monthly", true)]
        );
    }

    #[test]
    fn server_view_reads_only_fresh_work_and_ship_for_other_pages() {
        let now = Instant::now();
        let connection = connected_modules(&["github", "claude_usage"]);
        let mut data = ServerData::default();
        data.apply_update(
            "ai.claude",
            &json!({
                "label": "server",
                "at": 1_800_000_000_000u64,
                "fiveHour": {"pct": 23.5, "resetsAt": 1_800_003_600_000u64},
                "weekly": {"pct": 40.0, "resetsAt": 1_800_086_400_000u64}
            }),
            0,
            600_000,
            now,
        );
        data.apply_update(
            "work",
            &json!({"sessions": [], "github": {"reviewRequests": [], "myPrs": [], "error": null}}),
            0,
            600_000,
            now,
        );
        data.apply_update(
            "ship",
            &json!({"shipped": [], "failed": [], "error": null}),
            0,
            600_000,
            now,
        );
        assert_eq!(data.usage(now, true).len(), 1);
        assert!(data.work(now, true).is_some());
        assert!(data.ship(now, true).is_some());
        assert!(data.usage(now, false).is_empty());
        assert!(data.work(now, false).is_none());
        assert!(data.ship(now, false).is_none());
        let later = now + Duration::from_millis(601_000);
        assert!(data.usage(later, true).is_empty());
        assert!(data.work(later, true).is_none());
        assert!(data.ship(later, true).is_none());
        assert_eq!(
            data.usage_freshness(ProviderId::Claude, later, true),
            Freshness::Stale
        );
        assert_eq!(data.work_freshness(later, true), Freshness::Stale);
        assert_eq!(data.ship_freshness(later, true), Freshness::Stale);
        assert!(data.apply_update("ai.claude", &json!("bad"), 0, 600_000, now));
        assert!(data.usage(now, true).is_empty());
        let _ = connection;
    }
}
