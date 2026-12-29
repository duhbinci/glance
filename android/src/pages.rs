//! Standalone data and small view helpers for the Music, System and Shortcuts pages.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use slint::{ComponentHandle, ModelRc, Rgb8Pixel, SharedPixelBuffer, SharedString, VecModel};

use glance_core::Timestamp;
use glance_core::clock::{ClockModel, ClockOptions};

use crate::GlanceApp;
use crate::server_model::{GpuData, MediaCover, MediaState, ServerView};
use crate::ui::ShortcutItem;

/// Slint-ready values for the System page.
#[derive(Clone, Debug, PartialEq)]
pub struct SystemViewModel {
    /// CPU load without the percent sign.
    pub cpu_value: SharedString,
    /// CPU unit.
    pub cpu_unit: SharedString,
    /// CPU model and temperature line.
    pub cpu_sub: SharedString,
    /// GPU load without the percent sign.
    pub gpu_value: SharedString,
    /// GPU unit.
    pub gpu_unit: SharedString,
    /// GPU model and temperature line.
    pub gpu_sub: SharedString,
    /// Used memory.
    pub memory_value: SharedString,
    /// Memory unit.
    pub memory_unit: SharedString,
    /// Memory total line.
    pub memory_sub: SharedString,
    /// Used video memory.
    pub vram_value: SharedString,
    /// Video memory unit.
    pub vram_unit: SharedString,
    /// Video memory total line.
    pub vram_sub: SharedString,
    /// Used disk share.
    pub disk_value: SharedString,
    /// Disk unit.
    pub disk_unit: SharedString,
    /// Disk total line.
    pub disk_sub: SharedString,
    /// Download rate value.
    pub download_value: SharedString,
    /// Download rate unit.
    pub download_unit: SharedString,
    /// Download rate note.
    pub download_sub: SharedString,
    /// Upload rate value.
    pub upload_value: SharedString,
    /// Upload rate unit.
    pub upload_unit: SharedString,
    /// Upload rate note.
    pub upload_sub: SharedString,
}

/// Sample System figures used by the view tests and the preview.
pub fn sample_system() -> SystemViewModel {
    let text = |value: &str| SharedString::from(value);
    SystemViewModel {
        cpu_value: text("23"),
        cpu_unit: text("%"),
        cpu_sub: text("Demo CPU · 48°C"),
        gpu_value: text("14"),
        gpu_unit: text("%"),
        gpu_sub: text("Demo graphics · 41°C"),
        memory_value: text("9.8"),
        memory_unit: text("GB"),
        memory_sub: text("of 32 GB"),
        vram_value: text("2.4"),
        vram_unit: text("GB"),
        vram_sub: text("of 8 GB"),
        disk_value: text("62"),
        disk_unit: text("%"),
        disk_sub: text("of 1.8 TB"),
        download_value: text("12.4"),
        download_unit: text("MB/s"),
        download_sub: text(""),
        upload_value: text("1.8"),
        upload_unit: text("MB/s"),
        upload_sub: text(""),
    }
}

/// Placeholder System figures shown when the empty/no-helper state is requested.
pub fn placeholder_system() -> SystemViewModel {
    let text = |value: &str| SharedString::from(value);
    SystemViewModel {
        cpu_value: text("–"),
        cpu_unit: text("%"),
        cpu_sub: text(""),
        gpu_value: text("–"),
        gpu_unit: text("%"),
        gpu_sub: text(""),
        memory_value: text("–"),
        memory_unit: text(""),
        memory_sub: text(""),
        vram_value: text("–"),
        vram_unit: text(""),
        vram_sub: text(""),
        disk_value: text("–"),
        disk_unit: text(""),
        disk_sub: text(""),
        download_value: text("–"),
        download_unit: text(""),
        download_sub: text(""),
        upload_value: text("–"),
        upload_unit: text(""),
        upload_sub: text(""),
    }
}

/// Splits a Server page percentage such as `75%` or `95% · data` into value,
/// unit and trailing detail.
fn percent_parts(text: &str) -> (String, String, String) {
    let (head, detail) = text.split_once(" \u{00b7} ").unwrap_or((text, ""));
    match head.strip_suffix('%') {
        Some(value) => (value.to_owned(), "%".to_owned(), detail.to_owned()),
        None => (head.to_owned(), String::new(), detail.to_owned()),
    }
}

/// Splits a Server page rate such as `5.0 MB/s` into value and unit.
fn rate_parts(text: &str) -> (String, String) {
    match text.split_once(' ') {
        Some((value, unit)) if !value.is_empty() => (value.to_owned(), unit.to_owned()),
        _ => (text.to_owned(), String::new()),
    }
}

/// Formats a byte count in gigabytes with one decimal, dropping a trailing `.0`.
fn gigabytes(bytes: u64) -> String {
    let text = format!("{:.1}", bytes as f64 / 1_073_741_824.0);
    text.strip_suffix(".0").map_or(text.clone(), str::to_owned)
}

/// GPU value and sub line, then video memory value, unit and sub line.
fn gpu_parts(gpu: Option<&GpuData>) -> (String, String, String, String, String) {
    let dash = "\u{2013}".to_owned();
    let Some(gpu) = gpu else {
        let missing = "Not reported".to_owned();
        return (dash.clone(), missing.clone(), dash, String::new(), missing);
    };
    let value = gpu.percent.map_or(dash.clone(), |percent| {
        format!("{:.0}", percent.clamp(0.0, 100.0))
    });
    let sub = match (gpu.name.as_deref(), gpu.temperature_c) {
        (Some(name), Some(temp)) => format!("{name} \u{00b7} {temp:.0}\u{00b0}C"),
        (Some(name), None) => name.to_owned(),
        (None, Some(temp)) => format!("{temp:.0}\u{00b0}C"),
        (None, None) => String::new(),
    };
    let (vram_value, vram_unit) = match gpu.vram_used {
        Some(used) => (gigabytes(used), "GB".to_owned()),
        None => (dash, String::new()),
    };
    let vram_sub = gpu
        .vram_total
        .map_or(String::new(), |total| format!("of {} GB", gigabytes(total)));
    (value, sub, vram_value, vram_unit, vram_sub)
}

/// Builds System page values from the selected helper. Figures the helper does
/// not report stay as dashes.
pub fn helper_system(server: &ServerView) -> SystemViewModel {
    let text = |value: &str| SharedString::from(value);
    let (cpu_value, cpu_unit, _) = percent_parts(&server.cpu);
    let (memory_value, memory_unit, _) = percent_parts(&server.memory);
    let (disk_value, disk_unit, disk_detail) = percent_parts(&server.disk);
    let (download_value, download_unit) = rate_parts(&server.download);
    let (upload_value, upload_unit) = rate_parts(&server.upload);
    let cpu_sub = if server.temperature == "\u{2013}" {
        String::new()
    } else {
        server.temperature.clone()
    };
    let (gpu_value, gpu_sub, vram_value, vram_unit, vram_sub) = gpu_parts(server.gpu.as_ref());
    SystemViewModel {
        cpu_value: text(&cpu_value),
        cpu_unit: text(if cpu_unit.is_empty() {
            "%"
        } else {
            cpu_unit.as_str()
        }),
        cpu_sub: text(&cpu_sub),
        gpu_value: text(&gpu_value),
        gpu_unit: text("%"),
        gpu_sub: text(&gpu_sub),
        memory_value: text(&memory_value),
        memory_unit: text(if memory_unit.is_empty() {
            "%"
        } else {
            memory_unit.as_str()
        }),
        memory_sub: text(""),
        vram_value: text(&vram_value),
        vram_unit: text(&vram_unit),
        vram_sub: text(&vram_sub),
        disk_value: text(&disk_value),
        disk_unit: text(if disk_unit.is_empty() {
            "%"
        } else {
            disk_unit.as_str()
        }),
        disk_sub: text(&disk_detail),
        download_value: text(&download_value),
        download_unit: text(&download_unit),
        download_sub: text(""),
        upload_value: text(&upload_value),
        upload_unit: text(&upload_unit),
        upload_sub: text(""),
    }
}

fn apply_system(ui: &GlanceApp, system: &SystemViewModel) {
    ui.set_system_cpu_value(system.cpu_value.clone());
    ui.set_system_cpu_unit(system.cpu_unit.clone());
    ui.set_system_cpu_sub(system.cpu_sub.clone());
    ui.set_system_gpu_value(system.gpu_value.clone());
    ui.set_system_gpu_unit(system.gpu_unit.clone());
    ui.set_system_gpu_sub(system.gpu_sub.clone());
    ui.set_system_memory_value(system.memory_value.clone());
    ui.set_system_memory_unit(system.memory_unit.clone());
    ui.set_system_memory_sub(system.memory_sub.clone());
    ui.set_system_vram_value(system.vram_value.clone());
    ui.set_system_vram_unit(system.vram_unit.clone());
    ui.set_system_vram_sub(system.vram_sub.clone());
    ui.set_system_disk_value(system.disk_value.clone());
    ui.set_system_disk_unit(system.disk_unit.clone());
    ui.set_system_disk_sub(system.disk_sub.clone());
    ui.set_system_download_value(system.download_value.clone());
    ui.set_system_download_unit(system.download_unit.clone());
    ui.set_system_download_sub(system.download_sub.clone());
    ui.set_system_upload_value(system.upload_value.clone());
    ui.set_system_upload_unit(system.upload_unit.clone());
    ui.set_system_upload_sub(system.upload_sub.clone());
}

/// Copies the selected helper's System figures into the page.
pub fn apply_system_to_ui(ui: &GlanceApp, server: &ServerView) {
    apply_system(ui, &helper_system(server));
}

/// Preview-only: shows sample System figures.
pub fn apply_preview_system(ui: &GlanceApp) {
    apply_system(ui, &sample_system());
}

/// Sample helper actions laid out in the 4 by 3 Shortcuts grid.
pub fn sample_shortcuts() -> Vec<ShortcutItem> {
    const ACTIONS: [(&str, &str, &str); 12] = [
        ("terminal", "Terminal", "terminal"),
        ("explorer", "File Explorer", "explorer"),
        ("vscode", "VS Code", "vscode"),
        ("browser", "Browser", "browser"),
        ("applemusic", "Apple Music", "applemusic"),
        ("settings", "Settings", "settings"),
        ("snip", "Snipping Tool", "snip"),
        ("taskmgr", "Task Manager", "taskmgr"),
        ("mute", "Mute", "mute"),
        ("monitoroff", "Monitor off", "monitoroff"),
        ("lock", "Lock", "lock"),
        ("server", "Server", "phone-settings"),
    ];
    ACTIONS
        .iter()
        .enumerate()
        .map(|(index, &(id, label, icon))| ShortcutItem {
            id: SharedString::from(id),
            label: SharedString::from(label),
            icon: SharedString::from(icon),
            symbol: SharedString::from(""),
            col: i32::try_from(index % 4).unwrap_or(0),
            row: i32::try_from(index / 4).unwrap_or(0),
        })
        .collect()
}

/// Applies the standalone Music, System and Shortcuts properties to the UI.
pub fn apply_to_ui(ui: &GlanceApp, empty: bool, playing: bool, volume: f32) {
    // Helper figures arrive through `apply_system_to_ui`; until then the page
    // shows dashes instead of demo numbers.
    apply_system(ui, &placeholder_system());
    let shortcuts = if empty {
        Vec::new()
    } else {
        sample_shortcuts()
    };
    ui.set_shortcut_items(ModelRc::new(VecModel::from(shortcuts)));

    ui.set_music_source(SharedString::from("NOW PLAYING"));
    ui.set_music_title(SharedString::from("Nothing playing"));
    ui.set_music_artist(SharedString::from(""));
    ui.set_music_album(SharedString::from(""));
    ui.set_music_progress(0.0);
    ui.set_music_time(SharedString::from(""));
    ui.set_music_ends(SharedString::from(""));
    ui.set_music_playing(playing);
    ui.set_music_has_track(false);
    ui.set_music_volume(volume);
    ui.set_music_has_volume(false);
}

/// Slint-ready values for the Music page.
#[derive(Clone, Debug, PartialEq)]
pub struct MusicViewModel {
    /// Player name, or `NOW PLAYING`.
    pub source: String,
    /// Track title, or `Nothing playing`.
    pub title: String,
    /// Artist line.
    pub artist: String,
    /// Album line.
    pub album: String,
    /// True while playing.
    pub playing: bool,
    /// True when a track is loaded.
    pub has_track: bool,
    /// Position over duration, 0 to 1.
    pub progress: f32,
    /// Time left such as `-03:42`, or the time played when the length is unknown.
    pub time: String,
    /// Milliseconds until the track ends, when known.
    pub remaining_ms: Option<u64>,
    /// Output volume, 0 to 1 (0 when muted).
    pub volume: f32,
    /// True when the helper reports a volume level (or mute), even with no track.
    pub has_volume: bool,
}

/// Formats milliseconds as `mm:ss`, or `hh:mm:ss` from an hour up or when `with_hours` is set.
pub fn format_track_time(ms: u64, with_hours: bool) -> String {
    let seconds = ms / 1000;
    let (hours, minutes, seconds) = (seconds / 3600, (seconds / 60) % 60, seconds % 60);
    if hours > 0 || with_hours {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

/// Clock time at which a track with `left_ms` to go ends, such as `Ends at 02:39 PM`.
fn ends_at(now: Timestamp, left_ms: u64, zone: &str, twelve_hour: bool) -> String {
    let left = i64::try_from(left_ms / 1000).unwrap_or(0);
    Timestamp::from_second(now.as_second().saturating_add(left))
        .ok()
        .and_then(|end| {
            let options = ClockOptions {
                twelve_hour,
                nepali_digits: false,
            };
            ClockModel::from_instant(end, zone, options).ok()
        })
        .map(|clock| {
            format!("Ends at {} {}", clock.time, clock.am_pm.to_uppercase())
                .trim_end()
                .to_owned()
        })
        .unwrap_or_default()
}

/// Builds Music page values from the helper's `media` topic at `now`.
pub fn music_view(media: Option<&MediaState>, now: std::time::Instant) -> MusicViewModel {
    let data = media.map(|state| &state.data);
    let volume = data.map_or(0.0, |data| {
        if data.muted {
            0.0
        } else {
            data.volume.unwrap_or(0.0)
        }
    }) as f32;
    let has_volume = data.is_some_and(|data| data.volume.is_some() || data.muted);
    let Some((state, title)) = media.and_then(|state| Some((state, state.data.title.clone()?)))
    else {
        return MusicViewModel {
            source: data
                .and_then(|data| data.source.clone())
                .unwrap_or_else(|| "NOW PLAYING".to_owned()),
            title: "Nothing playing".to_owned(),
            artist: String::new(),
            album: String::new(),
            playing: false,
            has_track: false,
            progress: 0.0,
            time: String::new(),
            remaining_ms: None,
            volume,
            has_volume,
        };
    };
    let data = &state.data;
    let position = state.position_at(now);
    let progress = match (position, data.duration_ms) {
        (Some(position), Some(duration)) if duration > 0 => {
            (position as f64 / duration as f64).clamp(0.0, 1.0) as f32
        }
        _ => 0.0,
    };
    // A long video keeps its hours to the end, so the text never changes shape.
    let long = data.duration_ms.is_some_and(|ms| ms >= 3_600_000);
    let remaining_ms = match (position, data.duration_ms) {
        (Some(position), Some(duration)) if duration > 0 => Some(duration.saturating_sub(position)),
        _ => None,
    };
    MusicViewModel {
        source: data
            .source
            .clone()
            .unwrap_or_else(|| "NOW PLAYING".to_owned()),
        title,
        artist: data.artist.clone().unwrap_or_default(),
        album: data.album.clone().unwrap_or_default(),
        playing: data.playing,
        has_track: true,
        progress,
        time: match (remaining_ms, position) {
            (Some(left), _) => format!("-{}", format_track_time(left, long)),
            (None, Some(position)) => format_track_time(position, false),
            (None, None) => String::new(),
        },
        remaining_ms,
        volume,
        has_volume,
    }
}

/// Copies the selected helper's `media` value into the Music page.
/// `zone` is the Home time zone, used for the time the track ends.
pub fn apply_music_to_ui(
    ui: &GlanceApp,
    media: Option<&MediaState>,
    covers: &CoverLoader,
    zone: &str,
) {
    let view = music_view(media, std::time::Instant::now());
    ui.set_music_source(SharedString::from(view.source));
    ui.set_music_title(SharedString::from(view.title));
    ui.set_music_artist(SharedString::from(view.artist));
    ui.set_music_album(SharedString::from(view.album));
    ui.set_music_progress(view.progress);
    ui.set_music_time(SharedString::from(view.time));
    let ends = view.remaining_ms.map_or_else(String::new, |left| {
        ends_at(Timestamp::now(), left, zone, ui.get_config_twelve_hour())
    });
    ui.set_music_ends(SharedString::from(ends));
    ui.set_music_playing(view.playing);
    ui.set_music_has_track(view.has_track);
    ui.set_music_volume(view.volume);
    ui.set_music_has_volume(view.has_volume);
    let song = media.and_then(|state| {
        let title = state.data.title.as_deref()?;
        Some((
            title,
            state.data.artist.as_deref().unwrap_or_default(),
            state.levels.as_slice(),
        ))
    });
    crate::ridge::show(ui, song);
    covers.show(ui, media.and_then(|state| state.cover.as_ref()));
}

/// What the UI thread has to do after the wanted cover was looked at.
#[derive(Debug, PartialEq)]
enum CoverStep {
    /// Same cover as last time: it is shown, decoding, or known to be bad.
    Keep,
    /// No cover is wanted: empty the tile.
    Clear,
    /// Decode `jpeg` and hand the result back with `generation`.
    Decode {
        generation: u64,
        jpeg: Arc<[u8]>,
        /// True for another track, whose cover must not stay up while decoding.
        clear: bool,
    },
}

/// Which cover the Music page wants, and which decode may still deliver it.
#[derive(Debug, Default)]
struct CoverTracker {
    wanted: Option<MediaCover>,
    generation: u64,
}

impl CoverTracker {
    /// Records `cover` as wanted. A changed track id or changed bytes start a new
    /// generation, which makes every earlier decode stale.
    fn want(&mut self, cover: Option<&MediaCover>) -> CoverStep {
        if self.wanted.as_ref() == cover {
            return CoverStep::Keep;
        }
        let same_track = matches!(
            (&self.wanted, cover),
            (Some(old), Some(new)) if old.track_id == new.track_id
        );
        self.wanted = cover.cloned();
        self.generation = self.generation.wrapping_add(1);
        match cover.and_then(|cover| cover.jpeg.clone()) {
            Some(jpeg) => CoverStep::Decode {
                generation: self.generation,
                jpeg,
                clear: !same_track,
            },
            None => CoverStep::Clear,
        }
    }

    /// True when the decode started as `generation` is still the wanted one.
    fn is_current(&self, generation: u64) -> bool {
        self.generation == generation
    }
}

/// Decodes Music page covers off the UI thread, once per cover.
#[derive(Clone, Debug, Default)]
pub struct CoverLoader {
    tracker: Arc<Mutex<CoverTracker>>,
}

impl CoverLoader {
    fn tracker(&self) -> MutexGuard<'_, CoverTracker> {
        self.tracker.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Shows `cover` in the Music page's cover tile. Call on the UI thread.
    fn show(&self, ui: &GlanceApp, cover: Option<&MediaCover>) {
        let step = self.tracker().want(cover);
        match step {
            CoverStep::Keep => {}
            CoverStep::Clear => set_cover(ui, None),
            CoverStep::Decode {
                generation,
                jpeg,
                clear,
            } => {
                if clear {
                    set_cover(ui, None);
                }
                let covers = self.clone();
                let weak = ui.as_weak();
                let spawned = std::thread::Builder::new()
                    .name("glance-cover".to_owned())
                    .spawn(move || {
                        let pixels = CoverPixels::decode(&jpeg);
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = weak.upgrade() {
                                covers.finish(&ui, generation, pixels);
                            }
                        });
                    });
                if let Err(error) = spawned {
                    eprintln!("Glance: cover decoder failed to start: {error}");
                    self.finish(ui, generation, None);
                }
            }
        }
    }

    /// Puts a decode result on screen unless a newer cover has been wanted since.
    fn finish(&self, ui: &GlanceApp, generation: u64, pixels: Option<CoverPixels>) {
        if self.tracker().is_current(generation) {
            set_cover(ui, pixels);
        }
    }
}

/// A decoded cover and the colour wash the Music page stretches over its sky.
struct CoverPixels {
    cover: SharedPixelBuffer<Rgb8Pixel>,
    ambient: SharedPixelBuffer<Rgb8Pixel>,
}

impl CoverPixels {
    fn decode(jpeg: &[u8]) -> Option<Self> {
        let cover = decode_jpeg(jpeg)?;
        let ambient = ambient(&cover);
        Some(Self { cover, ambient })
    }
}

/// Averages a cover down to a few colours and smooths them into a small picture that can be
/// stretched over the whole page.
pub fn ambient(cover: &SharedPixelBuffer<Rgb8Pixel>) -> SharedPixelBuffer<Rgb8Pixel> {
    use image::imageops::{FilterType, resize};
    let Some(full) =
        image::RgbImage::from_raw(cover.width(), cover.height(), cover.as_bytes().to_vec())
    else {
        return SharedPixelBuffer::new(1, 1);
    };
    let mut colours = resize(&full, 5, 4, FilterType::Triangle);
    // Averaging greys the colours, so push them away from their brightness again.
    for pixel in colours.pixels_mut() {
        let grey = pixel.0.iter().map(|&value| f32::from(value)).sum::<f32>() / 3.0;
        for value in &mut pixel.0 {
            *value = (grey + (f32::from(*value) - grey) * 1.9).clamp(0.0, 255.0) as u8;
        }
    }
    let smooth = resize(&colours, 96, 48, FilterType::CatmullRom);
    SharedPixelBuffer::clone_from_slice(smooth.as_raw(), smooth.width(), smooth.height())
}

fn set_cover(ui: &GlanceApp, pixels: Option<CoverPixels>) {
    ui.set_music_has_cover(pixels.is_some());
    let (cover, ambient) = pixels.map_or_else(Default::default, |pixels| {
        (
            slint::Image::from_rgb8(pixels.cover),
            slint::Image::from_rgb8(pixels.ambient),
        )
    });
    ui.set_music_cover(cover);
    ui.set_music_ambient(ambient);
}

const COVER_MAX_DIMENSION: u32 = 1024;
const COVER_MAX_ALLOC: u64 = 16 * 1024 * 1024;

/// Decodes JPEG bytes into pixels; malformed or oversized data gives `None`.
pub fn decode_jpeg(bytes: &[u8]) -> Option<SharedPixelBuffer<Rgb8Pixel>> {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(COVER_MAX_DIMENSION);
    limits.max_image_height = Some(COVER_MAX_DIMENSION);
    limits.max_alloc = Some(COVER_MAX_ALLOC);
    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Jpeg);
    reader.limits(limits);
    let rgb = reader.decode().ok()?.into_rgb8();
    Some(SharedPixelBuffer::clone_from_slice(
        rgb.as_raw(),
        rgb.width(),
        rgb.height(),
    ))
}

/// Adjusts a 0 to 1 volume level and clamps it to the valid range.
pub fn adjust_volume(volume: f32, delta: f32) -> f32 {
    if !volume.is_finite() {
        return 0.0;
    }
    (volume + delta).clamp(0.0, 1.0)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    use slint::platform::{Platform, PlatformError, WindowAdapter};
    use std::rc::Rc;

    struct TestPlatform;

    impl Platform for TestPlatform {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
            Ok(MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer))
        }
    }

    fn encode_jpeg(width: u32, height: u32) -> Vec<u8> {
        let img = image::RgbImage::new(width, height);
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut out)
            .encode_image(&img)
            .unwrap();
        out
    }

    fn cover(track: &str, jpeg: &[u8]) -> MediaCover {
        MediaCover {
            track_id: track.to_owned(),
            jpeg: Some(Arc::from(jpeg)),
        }
    }

    fn decode_of(step: CoverStep) -> (u64, bool) {
        match step {
            CoverStep::Decode {
                generation, clear, ..
            } => (generation, clear),
            other => panic!("expected a decode, got {other:?}"),
        }
    }

    #[test]
    fn each_cover_is_decoded_once_even_after_a_failure() {
        let mut tracker = CoverTracker::default();
        assert_eq!(tracker.want(None), CoverStep::Keep);
        let bad = cover("t1", b"not a jpeg");
        decode_of(tracker.want(Some(&bad)));
        // A failed decode leaves the tracker alone, so later ticks do nothing.
        assert_eq!(tracker.want(Some(&bad)), CoverStep::Keep);
        // Equal bytes in a new allocation, as after a reconnect, are not new.
        let resent = cover("t1", b"not a jpeg");
        assert_eq!(tracker.want(Some(&resent)), CoverStep::Keep);
    }

    #[test]
    fn new_bytes_for_a_track_are_decoded_without_blanking_the_tile() {
        let mut tracker = CoverTracker::default();
        let missing = MediaCover {
            track_id: "t1".to_owned(),
            jpeg: None,
        };
        assert_eq!(tracker.want(Some(&missing)), CoverStep::Clear);
        assert_eq!(tracker.want(Some(&missing)), CoverStep::Keep);
        let (first, clear) = decode_of(tracker.want(Some(&cover("t1", b"a"))));
        assert!(!clear);
        let (second, clear) = decode_of(tracker.want(Some(&cover("t1", b"b"))));
        assert!(!clear);
        assert!(!tracker.is_current(first));
        assert!(tracker.is_current(second));
    }

    #[test]
    fn a_track_change_clears_the_tile_and_outdates_the_old_decode() {
        let mut tracker = CoverTracker::default();
        let (old, clear) = decode_of(tracker.want(Some(&cover("t1", b"a"))));
        assert!(clear);
        let (new, clear) = decode_of(tracker.want(Some(&cover("t2", b"a"))));
        assert!(clear);
        assert!(!tracker.is_current(old));
        assert!(tracker.is_current(new));

        assert_eq!(tracker.want(None), CoverStep::Clear);
        assert!(!tracker.is_current(new));
        // The same cover coming back is decoded again; the old result stays stale.
        let (again, _) = decode_of(tracker.want(Some(&cover("t2", b"a"))));
        assert!(!tracker.is_current(new));
        assert!(tracker.is_current(again));
    }

    #[test]
    fn a_slow_decode_never_replaces_a_newer_cover() {
        // The Slint platform lives per thread; reuse it if this test thread has one.
        let _ = slint::platform::set_platform(Box::new(TestPlatform));
        let ui = GlanceApp::new().unwrap();
        let covers = CoverLoader::default();
        let (old, _) = decode_of(covers.tracker().want(Some(&cover("t1", b"a"))));
        let (new, _) = decode_of(covers.tracker().want(Some(&cover("t2", b"b"))));

        covers.finish(&ui, new, CoverPixels::decode(&encode_jpeg(6, 6)));
        covers.finish(&ui, old, CoverPixels::decode(&encode_jpeg(8, 8)));
        assert!(ui.get_music_has_cover());
        assert_eq!(ui.get_music_cover().size().width, 6);
        covers.finish(&ui, old, None);
        assert!(ui.get_music_has_cover());
    }

    #[test]
    fn decode_jpeg_rejects_huge_dimensions() {
        assert!(decode_jpeg(&encode_jpeg(8, 8)).is_some());
        assert!(decode_jpeg(&encode_jpeg(COVER_MAX_DIMENSION + 1, 1)).is_none());
        assert!(decode_jpeg(b"not a jpeg").is_none());
    }

    #[test]
    fn sample_system_has_all_readouts() {
        let view = sample_system();
        assert_eq!(view.cpu_value.as_str(), "23");
        assert_eq!(view.cpu_unit.as_str(), "%");
        assert!(!view.cpu_sub.is_empty());
        assert_eq!(view.memory_unit.as_str(), "GB");
        assert_eq!(view.disk_sub.as_str(), "of 1.8 TB");
        assert_eq!(view.download_unit.as_str(), "MB/s");
    }

    #[test]
    fn helper_system_splits_real_server_figures_and_keeps_unknowns_empty() {
        let mut server = crate::server_model::placeholder_server_view();
        let plain = helper_system(&server);
        assert_eq!(plain.cpu_value.as_str(), "–");
        assert_eq!(plain.cpu_unit.as_str(), "%");
        assert_eq!(plain.download_value.as_str(), "–");
        assert!(plain.download_unit.is_empty());
        assert_eq!(plain.gpu_value.as_str(), "–");

        server.cpu = "37%".to_owned();
        server.memory = "75%".to_owned();
        server.disk = "95% · data".to_owned();
        server.temperature = "52°C".to_owned();
        server.download = "5.0 MB/s".to_owned();
        server.upload = "2.0 KB/s".to_owned();
        let view = helper_system(&server);
        assert_eq!(view.cpu_value.as_str(), "37");
        assert_eq!(view.cpu_unit.as_str(), "%");
        assert_eq!(view.cpu_sub.as_str(), "52°C");
        assert_eq!(view.memory_value.as_str(), "75");
        assert_eq!(view.disk_value.as_str(), "95");
        assert_eq!(view.disk_sub.as_str(), "data");
        assert_eq!(view.download_value.as_str(), "5.0");
        assert_eq!(view.download_unit.as_str(), "MB/s");
        assert_eq!(view.upload_value.as_str(), "2.0");
        assert_eq!(view.upload_unit.as_str(), "KB/s");
        assert_eq!(view.vram_value.as_str(), "–");
    }

    #[test]
    fn helper_system_shows_gpu_and_vram() {
        let mut server = crate::server_model::placeholder_server_view();
        assert_eq!(helper_system(&server).gpu_sub.as_str(), "Not reported");
        server.gpu = Some(GpuData {
            name: Some("RTX 4070".to_owned()),
            percent: Some(12.4),
            temperature_c: Some(48.0),
            vram_used: Some(2_576_980_378),
            vram_total: Some(8_589_934_592),
        });
        let view = helper_system(&server);
        assert_eq!(view.gpu_value.as_str(), "12");
        assert_eq!(view.gpu_sub.as_str(), "RTX 4070 · 48°C");
        assert_eq!(view.vram_value.as_str(), "2.4");
        assert_eq!(view.vram_unit.as_str(), "GB");
        assert_eq!(view.vram_sub.as_str(), "of 8 GB");
    }

    #[test]
    fn end_time_follows_the_zone_and_clock_setting() {
        let now: Timestamp = "2026-12-28T08:50:30Z".parse().unwrap();
        assert_eq!(
            ends_at(now, 222_000, "Asia/Kathmandu", true),
            "Ends at 02:39 PM"
        );
        assert_eq!(
            ends_at(now, 222_000, "Asia/Kathmandu", false),
            "Ends at 14:39"
        );
        assert_eq!(ends_at(now, 222_000, "Nowhere/None", false), "");
    }

    #[test]
    fn track_time_formats_minutes_and_hours() {
        assert_eq!(format_track_time(0, false), "00:00");
        assert_eq!(format_track_time(61_999, false), "01:01");
        assert_eq!(format_track_time(3_725_000, false), "01:02:05");
        assert_eq!(format_track_time(61_999, true), "00:01:01");
    }

    #[test]
    fn cover_jpeg_decodes_and_garbage_does_not() {
        use base64::Engine as _;
        let mut jpeg = Vec::new();
        let pixels = image::RgbImage::from_pixel(4, 3, image::Rgb([200, 30, 60]));
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
            .encode_image(&pixels)
            .unwrap();
        let value = serde_json::json!({
            "trackId": "t1",
            "jpeg": base64::engine::general_purpose::STANDARD.encode(&jpeg),
        });
        let cover = crate::server_model::parse_media_cover(&value).unwrap();
        assert_eq!(cover.track_id, "t1");
        let image = decode_jpeg(cover.jpeg.as_deref().unwrap()).unwrap();
        assert_eq!((image.width(), image.height()), (4, 3));
        assert!(decode_jpeg(b"not a jpeg").is_none());
        let none = crate::server_model::parse_media_cover(
            &serde_json::json!({"trackId": "t2", "jpeg": null}),
        );
        assert!(none.unwrap().jpeg.is_none());
    }

    #[test]
    fn music_view_fills_track_and_empty_states() {
        use crate::server_model::MediaData;
        let now = std::time::Instant::now();
        let empty = music_view(None, now);
        assert_eq!(empty.title, "Nothing playing");
        assert!(!empty.has_track);

        let mut state = MediaState {
            data: MediaData {
                source: Some("Spotify".to_owned()),
                title: Some("Song".to_owned()),
                artist: Some("Artist".to_owned()),
                playing: true,
                position_ms: Some(60_000),
                duration_ms: Some(240_000),
                volume: Some(0.4),
                ..MediaData::default()
            },
            age_ms: 0,
            received_at: now,
            cover: None,
            levels: Vec::new(),
        };
        let view = music_view(Some(&state), now);
        assert_eq!(view.source, "Spotify");
        assert!(view.has_track && view.playing);
        assert_eq!(view.time, "-03:00");
        assert_eq!(view.remaining_ms, Some(180_000));
        assert!((view.progress - 0.25).abs() < 1e-6);
        assert!((view.volume - 0.4).abs() < 1e-6);

        state.data.title = None;
        state.data.muted = true;
        let idle = music_view(Some(&state), now);
        assert_eq!(idle.title, "Nothing playing");
        assert!(!idle.playing);
        assert_eq!(idle.volume, 0.0);
        assert!(idle.has_volume);
        assert!(!music_view(None, now).has_volume);
    }

    #[test]
    fn placeholder_system_uses_dashes_without_totals() {
        let view = placeholder_system();
        assert_eq!(view.cpu_value.as_str(), "–");
        assert_eq!(view.cpu_unit.as_str(), "%");
        assert!(view.cpu_sub.is_empty());
        assert_eq!(view.memory_value.as_str(), "–");
        assert!(view.memory_sub.is_empty());
    }

    #[test]
    fn sample_shortcuts_fill_four_by_three_grid() {
        let items = sample_shortcuts();
        assert_eq!(items.len(), 12);
        for (index, item) in items.iter().enumerate() {
            assert!(!item.id.is_empty());
            assert!(!item.label.is_empty());
            assert_eq!(item.col, (index % 4) as i32);
            assert_eq!(item.row, (index / 4) as i32);
        }
        assert_eq!(items[0].id.as_str(), "terminal");
        assert_eq!(items[11].id.as_str(), "server");
    }

    #[test]
    fn volume_clamps_to_zero_and_one() {
        assert!((adjust_volume(0.0, 0.1) - 0.1).abs() < 1e-6);
        assert!((adjust_volume(0.95, 0.1) - 1.0).abs() < 1e-6);
        assert!((adjust_volume(0.05, -0.1) - 0.0).abs() < 1e-6);
        assert_eq!(adjust_volume(f32::NAN, 0.1), 0.0);
    }
}
