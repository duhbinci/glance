//! Windows media session module (contract: docs/windows-helper.md, module `media`).
//! Reads now playing from `GlobalSystemMediaTransportControlsSessionManager`, volume and mute
//! from the default render endpoint, and runs the transport and volume actions. Every WinRT and
//! COM call runs on one dedicated worker thread that initialised COM (multithreaded).
#![allow(unsafe_code)]

use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use glance_protocol::{Action, Ident, Topic};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, oneshot};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionMediaProperties as MediaProperties,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus,
};
use windows::Storage::Streams::{DataReader, IInputStream};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eMultimedia, eRender};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::core::Interface;

use crate::module::{ActionFuture, ActionPermission, BoxFuture, Module, ModuleContext, ModuleInfo};

const MEDIA_TTL: Duration = Duration::from_secs(5);
const COVER_TTL: Duration = Duration::from_secs(600);
const POLL: Duration = Duration::from_secs(1);
const VOLUME_STEP: f32 = 0.05;
const COVER_SIDE: u32 = 320;
const MAX_COVER_BASE64: usize = 96 * 1024;
/// Largest thumbnail stream read before decoding.
const MAX_THUMBNAIL_BYTES: u64 = 16 * 1024 * 1024;
/// 100 ns ticks between 1601 (Windows' epoch) and 1970.
const EPOCH_GAP: i64 = 116_444_736_000_000_000;

const ACTIONS: [(&str, &str); 6] = [
    ("previous", "Previous"),
    ("play_pause", "Play or pause"),
    ("next", "Next"),
    ("volume_up", "Volume up"),
    ("volume_down", "Volume down"),
    ("mute", "Mute"),
];

/// Longest wait for one worker reply before the worker is replaced.
const WORKER_TIMEOUT: Duration = Duration::from_secs(3);
/// Polls that retry a missing cover for the same track.
const COVER_RETRIES: u8 = 5;
/// Interval for republishing the current cover so late subscribers get it.
const COVER_REPUBLISH: Duration = Duration::from_secs(60);

/// One snapshot reply: the `media` value, the track id and, when asked, the cover JPEG.
type Snapshot = (Value, Option<String>, Option<String>);

/// Work sent to the worker thread.
enum Request {
    /// Reads the `media` value and the current track id. The cover is read from the same media
    /// properties unless the track id equals `skip_cover_for`.
    Snapshot {
        skip_cover_for: Option<String>,
        reply: oneshot::Sender<Snapshot>,
    },
    /// Runs one action by id.
    Action(String, oneshot::Sender<Result<(), String>>),
}

/// Why a worker request failed.
enum WorkerError {
    /// The worker could not be started or reached.
    Stopped,
    /// The worker did not answer in time and was replaced.
    TimedOut,
}

/// Windows media session module.
pub struct MediaModule {
    requests: Mutex<mpsc::Sender<Request>>,
    acted: Arc<Notify>,
}

fn spawn_worker() -> Result<mpsc::Sender<Request>, String> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("glance-media".into())
        .spawn(move || worker(rx))
        .map_err(|error| format!("cannot start the media thread: {error}"))?;
    Ok(tx)
}

impl MediaModule {
    /// Creates the module and starts its worker thread.
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            requests: Mutex::new(spawn_worker()?),
            acted: Arc::new(Notify::new()),
        })
    }

    fn send(&self, request: Request) -> bool {
        self.requests
            .lock()
            .is_ok_and(|tx| tx.send(request).is_ok())
    }

    /// Replaces a stalled worker. Dropping the old sender lets the old thread exit once its
    /// current call returns.
    fn replace_worker(&self) -> bool {
        tracing::warn!("media worker stalled; starting a fresh one");
        match (spawn_worker(), self.requests.lock()) {
            (Ok(tx), Ok(mut guard)) => {
                *guard = tx;
                true
            }
            (Err(error), _) => {
                tracing::warn!(error = %error, "cannot replace the media worker");
                false
            }
            _ => false,
        }
    }

    /// Sends one request and waits for its reply, replacing the worker on a timeout.
    async fn call<T>(
        &self,
        make: impl FnOnce(oneshot::Sender<T>) -> Request,
    ) -> Result<T, WorkerError> {
        let (tx, rx) = oneshot::channel();
        if !self.send(make(tx)) {
            return Err(WorkerError::Stopped);
        }
        match tokio::time::timeout(WORKER_TIMEOUT, rx).await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(_)) => Err(WorkerError::Stopped),
            Err(_) => {
                if self.replace_worker() {
                    Err(WorkerError::TimedOut)
                } else {
                    Err(WorkerError::Stopped)
                }
            }
        }
    }
}

fn topic(name: &str) -> Topic {
    Topic::parse(name).unwrap_or_else(|_| unreachable!())
}

impl Module for MediaModule {
    fn info(&self) -> ModuleInfo {
        ModuleInfo {
            id: Ident::parse("media").unwrap_or_else(|_| unreachable!()),
            topics: vec![topic("media"), topic("media.cover")],
            actions: ACTIONS
                .iter()
                .map(|(id, label)| Action {
                    id: Ident::parse(id).unwrap_or_else(|_| unreachable!()),
                    label: (*label).to_string(),
                })
                .collect(),
        }
    }

    fn action_permission(&self) -> ActionPermission {
        ActionPermission::Media
    }

    fn run(&self, ctx: ModuleContext) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let media = topic("media");
            let cover = topic("media.cover");
            loop {
                ctx.wanted(&media).await;
                let mut last_track: Option<Option<String>> = None;
                let mut jpeg: Option<String> = None;
                let mut retries_left = 0u8;
                let mut last_cover_publish = tokio::time::Instant::now();
                while ctx.is_wanted(&media) {
                    // Skip the cover read when it is already known (or retries ran out) for
                    // the last track; otherwise read it from the same properties.
                    let skip_cover_for = match &last_track {
                        Some(track) if jpeg.is_some() || retries_left == 0 => track.clone(),
                        _ => None,
                    };
                    let reply = self
                        .call(|reply| Request::Snapshot {
                            skip_cover_for,
                            reply,
                        })
                        .await;
                    let (value, track, new_jpeg) = match reply {
                        Ok(snapshot) => snapshot,
                        Err(WorkerError::TimedOut) => {
                            tokio::time::sleep(POLL).await;
                            continue;
                        }
                        Err(WorkerError::Stopped) => return,
                    };
                    ctx.publish(&media, value, MEDIA_TTL);
                    let changed = last_track.as_ref() != Some(&track);
                    let mut publish_cover = false;
                    if changed {
                        jpeg = new_jpeg;
                        retries_left = if track.is_some() && jpeg.is_none() {
                            COVER_RETRIES
                        } else {
                            0
                        };
                        last_track = Some(track.clone());
                        publish_cover = true;
                    } else if jpeg.is_none() && new_jpeg.is_some() {
                        jpeg = new_jpeg;
                        retries_left = 0;
                        publish_cover = true;
                    } else if jpeg.is_none() && retries_left > 0 {
                        retries_left -= 1;
                    }
                    if publish_cover || last_cover_publish.elapsed() >= COVER_REPUBLISH {
                        ctx.publish(&cover, json!({"trackId": track, "jpeg": jpeg}), COVER_TTL);
                        last_cover_publish = tokio::time::Instant::now();
                    }
                    tokio::select! {
                        () = tokio::time::sleep(POLL) => {}
                        () = self.acted.notified() => {}
                    }
                }
            }
        })
    }

    fn handle_action(&self, action: &Ident) -> ActionFuture<'_> {
        let id = action.as_str().to_string();
        Box::pin(async move {
            let result = match self.call(|reply| Request::Action(id, reply)).await {
                Ok(result) => result,
                Err(WorkerError::TimedOut) => Err("the media player did not answer".to_string()),
                Err(WorkerError::Stopped) => Err("media thread stopped".to_string()),
            };
            self.acted.notify_one();
            result
        })
    }
}

/// Worker thread: owns the session manager and answers requests until the module is dropped.
fn worker(rx: mpsc::Receiver<Request>) {
    // SAFETY: plain COM initialisation for this thread; a repeated call of the same kind is harmless.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let mut player = Player { manager: None };
    while let Ok(request) = rx.recv() {
        match request {
            Request::Snapshot {
                skip_cover_for,
                reply,
            } => {
                let _ = reply.send(player.snapshot(skip_cover_for.as_deref()));
            }
            Request::Action(id, reply) => {
                let _ = reply.send(player.act(&id));
            }
        }
    }
}

struct Player {
    manager: Option<Manager>,
}

/// One read of the current session.
struct NowPlaying {
    source: String,
    title: String,
    artist: String,
    album: String,
    playing: bool,
    position_ms: u64,
    duration_ms: u64,
}

impl Player {
    fn session(&mut self) -> Option<Session> {
        if self.manager.is_none() {
            self.manager = Manager::RequestAsync().ok()?.join().ok();
        }
        self.manager.as_ref()?.GetCurrentSession().ok()
    }

    fn now(&mut self) -> Option<(NowPlaying, MediaProperties)> {
        let session = self.session()?;
        let props = session.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
        let title = props.Title().ok()?.to_string();
        if title.is_empty() {
            return None;
        }
        let playing = session
            .GetPlaybackInfo()
            .ok()
            .and_then(|info| info.PlaybackStatus().ok())
            == Some(PlaybackStatus::Playing);
        let timeline = session.GetTimelineProperties().ok()?;
        let start = timeline.StartTime().map(|t| t.Duration).unwrap_or(0);
        let end = timeline.EndTime().map(|t| t.Duration).unwrap_or(0);
        let position = timeline.Position().map(|t| t.Duration).unwrap_or(0);
        let updated = timeline
            .LastUpdatedTime()
            .map(|t| t.UniversalTime)
            .unwrap_or(0);
        let now_ticks = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_nanos() / 100).unwrap_or(0))
            .saturating_add(EPOCH_GAP);
        let (position_ms, duration_ms) =
            position_and_duration(start, end, position, updated, now_ticks, playing);
        let now = NowPlaying {
            source: friendly_source(
                &session
                    .SourceAppUserModelId()
                    .map(|id| id.to_string())
                    .unwrap_or_default(),
            ),
            title,
            artist: props.Artist().map(|t| t.to_string()).unwrap_or_default(),
            album: props
                .AlbumTitle()
                .map(|t| t.to_string())
                .unwrap_or_default(),
            playing,
            position_ms,
            duration_ms,
        };
        Some((now, props))
    }

    /// Reads the media value and track id; the cover comes from the same media-properties read,
    /// unless the track id equals `skip_cover_for`.
    fn snapshot(&mut self, skip_cover_for: Option<&str>) -> Snapshot {
        let level = volume().and_then(|endpoint| {
            // SAFETY: COM calls on the worker thread, which initialised COM.
            unsafe {
                Some((
                    endpoint.GetMasterVolumeLevelScalar().ok()?,
                    endpoint.GetMute().ok()?.as_bool(),
                ))
            }
        });
        let read = self.now();
        let track = read
            .as_ref()
            .map(|(n, _)| track_id(&n.title, &n.artist, &n.album));
        let jpeg = match (&read, &track) {
            (Some((_, props)), Some(id)) if skip_cover_for != Some(id.as_str()) => cover(props),
            _ => None,
        };
        let value = media_value(read.as_ref().map(|(n, _)| n), level, track.as_deref());
        (value, track, jpeg)
    }
}

/// The `media.cover` JPEG (base64) from one media-properties read.
fn cover(props: &MediaProperties) -> Option<String> {
    let stream = props.Thumbnail().ok()?.OpenReadAsync().ok()?.join().ok()?;
    let size = stream.Size().ok()?;
    if size == 0 || size > MAX_THUMBNAIL_BYTES {
        return None;
    }
    let size = u32::try_from(size).ok()?;
    let reader = DataReader::CreateDataReader(&stream.cast::<IInputStream>().ok()?).ok()?;
    reader.LoadAsync(size).ok()?.join().ok()?;
    let mut bytes = vec![0u8; usize::try_from(size).ok()?];
    reader.ReadBytes(&mut bytes).ok()?;
    encode_cover(&bytes)
}

impl Player {
    fn act(&mut self, id: &str) -> Result<(), String> {
        match id {
            "volume_up" => return step_volume(VOLUME_STEP),
            "volume_down" => return step_volume(-VOLUME_STEP),
            "mute" => return toggle_mute(),
            _ => {}
        }
        let session = self.session().ok_or("nothing is playing")?;
        let done = match id {
            "previous" => session.TrySkipPreviousAsync().and_then(|op| op.join()),
            "play_pause" => session.TryTogglePlayPauseAsync().and_then(|op| op.join()),
            "next" => session.TrySkipNextAsync().and_then(|op| op.join()),
            _ => return Err("unknown action".to_string()),
        };
        match done {
            Ok(true) => Ok(()),
            Ok(false) => Err("the player refused the command".to_string()),
            Err(error) => Err(error.message().to_string()),
        }
    }
}

/// The default render endpoint's volume control.
fn volume() -> Option<IAudioEndpointVolume> {
    // SAFETY: COM calls on the worker thread, which initialised COM.
    unsafe {
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = devices.GetDefaultAudioEndpoint(eRender, eMultimedia).ok()?;
        device
            .Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)
            .ok()
    }
}

fn step_volume(delta: f32) -> Result<(), String> {
    let endpoint = volume().ok_or("no audio output")?;
    // SAFETY: COM calls on the worker thread; a null event context is allowed.
    unsafe {
        let current = endpoint
            .GetMasterVolumeLevelScalar()
            .map_err(|e| e.message().to_string())?;
        endpoint
            .SetMasterVolumeLevelScalar(stepped(current, delta), std::ptr::null())
            .map_err(|e| e.message().to_string())
    }
}

fn toggle_mute() -> Result<(), String> {
    let endpoint = volume().ok_or("no audio output")?;
    // SAFETY: COM calls on the worker thread; a null event context is allowed.
    unsafe {
        let muted = endpoint.GetMute().map_err(|e| e.message().to_string())?;
        endpoint
            .SetMute(!muted.as_bool(), std::ptr::null())
            .map_err(|e| e.message().to_string())
    }
}

/// Volume after one step, clamped to 0..1.
fn stepped(current: f32, delta: f32) -> f32 {
    (current + delta).clamp(0.0, 1.0)
}

/// Position and duration in ms from timeline ticks (100 ns); position advances by the time since
/// `updated` while playing and stays within the duration. Duration 0 means unknown.
fn position_and_duration(
    start: i64,
    end: i64,
    position: i64,
    updated: i64,
    now: i64,
    playing: bool,
) -> (u64, u64) {
    let ms = |ticks: i64| u64::try_from(ticks / 10_000).unwrap_or(0);
    let duration = ms(end.saturating_sub(start));
    let elapsed = if playing && updated > EPOCH_GAP {
        now.saturating_sub(updated).max(0)
    } else {
        0
    };
    let mut pos = ms(position.saturating_add(elapsed));
    if duration > 0 {
        pos = pos.min(duration);
    }
    (pos, duration)
}

/// Stable id for one title/artist/album: the first 16 hex digits of their SHA-256.
fn track_id(title: &str, artist: &str, album: &str) -> String {
    let mut hash = Sha256::new();
    for part in [title, artist, album] {
        hash.update(part.as_bytes());
        hash.update([0u8]);
    }
    hash.finalize()
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn non_empty(text: &str) -> Value {
    if text.is_empty() {
        Value::Null
    } else {
        json!(text)
    }
}

/// The `media` topic value; every field present.
fn media_value(now: Option<&NowPlaying>, level: Option<(f32, bool)>, track: Option<&str>) -> Value {
    let volume = level.map(|(v, _)| (f64::from(v) * 100.0).round() / 100.0);
    let muted = level.is_some_and(|(_, m)| m);
    match now {
        Some(n) => json!({
            "source": non_empty(&n.source),
            "title": n.title,
            "artist": non_empty(&n.artist),
            "album": non_empty(&n.album),
            "playing": n.playing,
            "positionMs": n.position_ms,
            "durationMs": if n.duration_ms > 0 { json!(n.duration_ms) } else { Value::Null },
            "volume": volume,
            "muted": muted,
            "trackId": track,
        }),
        None => json!({
            "source": null, "title": null, "artist": null, "album": null,
            "playing": false, "positionMs": null, "durationMs": null,
            "volume": volume, "muted": muted, "trackId": null,
        }),
    }
}

/// Friendly app name from a `SourceAppUserModelId`.
fn friendly_source(id: &str) -> String {
    let lower = id.to_ascii_lowercase();
    let known = [
        ("applemusic", "Apple Music"),
        ("spotify", "Spotify"),
        ("msedge", "Edge"),
        ("chrome", "Chrome"),
        ("firefox", "Firefox"),
        ("vlc", "VLC"),
    ];
    if let Some((_, name)) = known.iter().find(|(key, _)| lower.contains(key)) {
        return (*name).to_string();
    }
    let mut name = id.rsplit(['\\', '/']).next().unwrap_or(id);
    name = name.split('!').next().unwrap_or(name);
    if name.to_ascii_lowercase().ends_with(".exe") {
        name = &name[..name.len() - 4];
    }
    // packaged apps: `Publisher.App_hash` → `App`
    if let Some((base, _)) = name.split_once('_') {
        name = base;
    }
    if let Some((_, app)) = name.rsplit_once('.') {
        name = app;
    }
    name.to_string()
}

/// Decodes a thumbnail, fits it in 320×320 and returns JPEG base64 within 96 KB.
fn encode_cover(bytes: &[u8]) -> Option<String> {
    let image = image::load_from_memory(bytes).ok()?;
    let image = if image.width() > COVER_SIDE || image.height() > COVER_SIDE {
        image.thumbnail(COVER_SIDE, COVER_SIDE)
    } else {
        image
    };
    let rgb = image.to_rgb8();
    for quality in [80u8, 60, 40] {
        let mut out = Vec::new();
        let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality);
        if rgb.write_with_encoder(encoder).is_err() {
            return None;
        }
        let text = base64::engine::general_purpose::STANDARD.encode(&out);
        if text.len() <= MAX_COVER_BASE64 {
            return Some(text);
        }
    }
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn friendly_names() {
        assert_eq!(
            friendly_source("AppleInc.AppleMusicWin_nzyj5cx40ttqa!App"),
            "Apple Music"
        );
        assert_eq!(friendly_source("Spotify.exe"), "Spotify");
        assert_eq!(friendly_source("chrome.exe"), "Chrome");
        assert_eq!(friendly_source("MSEdge"), "Edge");
        assert_eq!(friendly_source("Contoso.Player_abc123!App"), "Player");
        assert_eq!(friendly_source("C:\\Apps\\foobar2000.exe"), "foobar2000");
    }

    #[test]
    fn volume_steps_clamp() {
        assert!((stepped(0.98, VOLUME_STEP) - 1.0).abs() < f32::EPSILON);
        assert!(stepped(0.02, -VOLUME_STEP).abs() < f32::EPSILON);
        assert!((stepped(0.5, VOLUME_STEP) - 0.55).abs() < 1e-6);
    }

    #[test]
    fn position_advances_while_playing() {
        let updated = EPOCH_GAP + 1_000_000_000;
        let two_s = 20_000_000;
        let (pos, dur) = position_and_duration(
            0,
            2_150_000_000,
            610_000_000,
            updated,
            updated + two_s,
            true,
        );
        assert_eq!((pos, dur), (63_000, 215_000));
        let (pos, _) = position_and_duration(
            0,
            2_150_000_000,
            610_000_000,
            updated,
            updated + two_s,
            false,
        );
        assert_eq!(pos, 61_000);
        let (pos, _) = position_and_duration(0, 10_000_000, 0, updated, updated + two_s, true);
        assert_eq!(pos, 1_000);
    }

    #[test]
    fn track_id_is_stable_and_distinct() {
        assert_eq!(track_id("a", "b", "c"), track_id("a", "b", "c"));
        assert_ne!(track_id("ab", "", "c"), track_id("a", "b", "c"));
        assert_eq!(track_id("a", "b", "c").len(), 16);
    }

    #[test]
    fn empty_value_has_every_field() {
        let value = media_value(None, Some((0.42, true)), None);
        assert_eq!(value["volume"], json!(0.42));
        assert_eq!(value["muted"], json!(true));
        assert!(value["title"].is_null() && value["trackId"].is_null());
        assert_eq!(value.as_object().unwrap().len(), 10);
    }

    #[test]
    fn cover_is_resized_jpeg() {
        let image = image::RgbImage::from_pixel(800, 400, image::Rgb([200, 10, 10]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(image)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let text = encode_cover(&png).unwrap();
        let jpeg = base64::engine::general_purpose::STANDARD
            .decode(text)
            .unwrap();
        let decoded = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (320, 160));
    }

    #[test]
    fn cover_rejects_garbage_and_keeps_small_images() {
        assert_eq!(encode_cover(b"not an image"), None);
        let image = image::RgbImage::from_pixel(16, 8, image::Rgb([0, 128, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(image)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let jpeg = base64::engine::general_purpose::STANDARD
            .decode(encode_cover(&png).unwrap())
            .unwrap();
        let decoded = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (16, 8));
    }

    #[test]
    fn position_and_duration_clamps_and_ignores_unknown_time() {
        // Unknown end time: no duration and no clamp.
        assert_eq!(
            position_and_duration(0, 0, 5_000_000, 0, 0, false),
            (500, 0)
        );
        // A position past the end is clamped to the duration.
        assert_eq!(
            position_and_duration(0, 10_000_000, 50_000_000, 0, 0, false),
            (1_000, 1_000)
        );
        // End before start means an unknown duration.
        assert_eq!(
            position_and_duration(50_000_000, 10_000_000, 0, 0, 0, false),
            (0, 0)
        );
        // Negative ticks map to zero rather than wrapping.
        assert_eq!(position_and_duration(-10, -20, -30, 0, 0, true), (0, 0));
        // A missing or pre-epoch update time adds no elapsed time while playing.
        assert_eq!(
            position_and_duration(0, 10_000_000, 1_000_000, 0, i64::MAX, true),
            (100, 1_000)
        );
        // Sub-millisecond ticks are truncated.
        assert_eq!(
            position_and_duration(0, 10_005_000, 9_999, 0, 0, false),
            (0, 1_000)
        );
    }

    #[test]
    fn position_does_not_rewind_when_the_clock_is_behind() {
        let updated = EPOCH_GAP + 10_000_000_000;
        let (pos, _) = position_and_duration(
            0,
            60_000_000_000,
            5_000_000_000,
            updated,
            updated - 5_000_000_000,
            true,
        );
        assert_eq!(pos, 500_000);
    }

    #[test]
    fn non_empty_maps_empty_text_to_null() {
        assert_eq!(non_empty(""), Value::Null);
        assert_eq!(non_empty("x"), json!("x"));
    }

    #[test]
    fn media_value_formats_a_playing_track() {
        let now = NowPlaying {
            source: "Spotify".to_string(),
            title: "Song".to_string(),
            artist: String::new(),
            album: "Album".to_string(),
            playing: true,
            position_ms: 12_000,
            duration_ms: 0,
        };
        let value = media_value(Some(&now), Some((0.426, false)), Some("abc"));
        assert_eq!(value["source"], json!("Spotify"));
        assert_eq!(value["title"], json!("Song"));
        assert_eq!(value["artist"], Value::Null);
        assert_eq!(value["album"], json!("Album"));
        assert_eq!(value["playing"], json!(true));
        assert_eq!(value["positionMs"], json!(12_000));
        assert_eq!(value["durationMs"], Value::Null);
        assert_eq!(value["trackId"], json!("abc"));
        assert_eq!(value["muted"], json!(false));
        let volume = value["volume"].as_f64().unwrap();
        assert!((volume - 0.43).abs() < 1e-9);
        assert_eq!(value.as_object().unwrap().len(), 10);
    }

    #[test]
    fn media_value_without_a_track_or_volume() {
        let value = media_value(None, None, None);
        assert!(value["volume"].is_null());
        assert_eq!(value["muted"], json!(false));
        assert_eq!(value["playing"], json!(false));
        assert!(value["positionMs"].is_null());
        assert!(value["durationMs"].is_null());
        assert!(value["source"].is_null());
        assert!(value["title"].is_null());
        assert!(value["artist"].is_null());
        assert!(value["album"].is_null());
        assert!(value["trackId"].is_null());
        assert_eq!(value.as_object().unwrap().len(), 10);
    }

    #[test]
    fn friendly_source_falls_back_to_the_executable_name() {
        assert_eq!(friendly_source(""), "");
        assert_eq!(friendly_source("unknown.exe"), "unknown");
        assert_eq!(friendly_source("C:/Games/Retro/console"), "console");
        assert_eq!(friendly_source("SPOTIFY"), "Spotify");
        assert_eq!(friendly_source("com.example.player.Player"), "Player");
        assert_eq!(friendly_source("Publisher.App_hash!App"), "App");
    }

    #[test]
    fn volume_steps_stay_inside_the_range() {
        assert_eq!(stepped(0.0, -VOLUME_STEP), 0.0);
        assert_eq!(stepped(1.0, VOLUME_STEP), 1.0);
        assert_eq!(stepped(0.5, 0.0), 0.5);
    }

    #[test]
    fn module_metadata_lists_media_topics_and_actions() {
        let module = MediaModule::new().unwrap();
        let info = module.info();
        assert_eq!(info.id.as_str(), "media");
        let topics: Vec<&str> = info.topics.iter().map(Topic::as_str).collect();
        assert_eq!(topics, ["media", "media.cover"]);
        let actions: Vec<&str> = info
            .actions
            .iter()
            .map(|action| action.id.as_str())
            .collect();
        assert_eq!(
            actions,
            [
                "previous",
                "play_pause",
                "next",
                "volume_up",
                "volume_down",
                "mute"
            ]
        );
        assert_eq!(info.actions[1].label, "Play or pause");
        assert_eq!(module.action_permission(), ActionPermission::Media);
    }

    #[test]
    fn send_fails_after_the_worker_is_gone() {
        let (tx, rx) = mpsc::channel();
        let module = MediaModule {
            requests: Mutex::new(tx),
            acted: Arc::new(Notify::new()),
        };
        drop(rx);
        let (reply, _) = oneshot::channel();
        assert!(!module.send(Request::Action("mute".to_string(), reply)));
    }

    #[tokio::test]
    async fn call_maps_a_closed_channel_to_stopped() {
        let (tx, rx) = mpsc::channel();
        let module = MediaModule {
            requests: Mutex::new(tx),
            acted: Arc::new(Notify::new()),
        };
        drop(rx);
        let outcome = module
            .call(|reply| Request::Action("mute".to_string(), reply))
            .await;
        assert!(matches!(outcome, Err(WorkerError::Stopped)));
    }

    #[tokio::test]
    async fn call_maps_a_dropped_reply_to_stopped() {
        let (tx, rx) = mpsc::channel();
        let module = MediaModule {
            requests: Mutex::new(tx),
            acted: Arc::new(Notify::new()),
        };
        let receiver = std::thread::spawn(move || match rx.recv() {
            Ok(Request::Action(_, reply)) => drop(reply),
            _ => panic!("expected an action request"),
        });
        let outcome = module
            .call(|reply| Request::Action("mute".to_string(), reply))
            .await;
        assert!(matches!(outcome, Err(WorkerError::Stopped)));
        receiver.join().unwrap();
    }

    #[tokio::test]
    async fn action_on_a_stopped_worker_reports_it() {
        let (tx, rx) = mpsc::channel();
        let module = MediaModule {
            requests: Mutex::new(tx),
            acted: Arc::new(Notify::new()),
        };
        drop(rx);
        let action = Ident::parse("mute").unwrap();
        let outcome = module.handle_action(&action).await;
        assert_eq!(outcome, Err("media thread stopped".to_string()));
    }
}
