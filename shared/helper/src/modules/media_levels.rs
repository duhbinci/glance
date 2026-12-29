//! The pure half of topic `media.levels`: a loudness profile per track, built
//! from single level numbers. Binning, the remembered profiles, their file,
//! publish throttling and matching a player to its audio process.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::time::Instant;

use super::refresh::REFRESH_AFTER;

/// Parts a track is divided into.
pub(super) const BINS: usize = 120;
/// Tracks shorter than this are not profiled.
pub(super) const MIN_DURATION_MS: u64 = 30_000;
/// Profiles remembered.
const MAX_TRACKS: usize = 200;
/// Level shown as 0; 0 dB is shown as 100.
const FLOOR_DB: f32 = -48.0;
/// Weight, in percent, of a new pass over a bin that already has a value.
const NEW_WEIGHT: u32 = 30;
/// Shortest time between two publishes of one track.
const PUBLISH_EVERY: Duration = Duration::from_secs(4);
/// Shortest time between two writes of the file while the track stays.
const SAVE_EVERY: Duration = Duration::from_secs(60);
/// A larger profile file is not one of ours.
const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// Loudness per part of a track, 0..=100; None where not heard yet.
pub(super) type Bins = Vec<Option<u8>>;

/// A peak sample value (0..=1) on a decibel scale of 0..=100.
pub(super) fn loudness(peak: f32) -> u8 {
    // `max` also turns NaN into 0.
    let db = 20.0 * peak.max(0.0).log10();
    let scaled = ((db - FLOOR_DB) / -FLOOR_DB * 100.0).clamp(0.0, 100.0);
    // In 0..=100 by the line above.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let level = scaled.round() as u8;
    level
}

/// The bin of a position. `duration_ms` must not be 0.
pub(super) fn bin_of(position_ms: u64, duration_ms: u64) -> usize {
    let bin = u128::from(position_ms) * BINS as u128 / u128::from(duration_ms.max(1));
    usize::try_from(bin).map_or(BINS - 1, |bin| bin.min(BINS - 1))
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
struct Profile {
    track: String,
    bins: Bins,
}

#[derive(Default, Deserialize, Serialize)]
struct Stored {
    tracks: Vec<Profile>,
}

/// The samples of the current visit to one bin.
struct Pass {
    track: String,
    bin: usize,
    /// The value the bin had before this visit.
    before: Option<u8>,
    sum: u64,
    count: u64,
}

/// Remembered profiles, most recently heard last.
#[derive(Default)]
pub(super) struct Profiles {
    tracks: Vec<Profile>,
    pass: Option<Pass>,
}

impl Profiles {
    /// What is known about a track; all None for a new one.
    pub(super) fn bins(&self, track: &str) -> Bins {
        self.tracks
            .iter()
            .find(|profile| profile.track == track)
            .map_or_else(|| vec![None; BINS], |profile| profile.bins.clone())
    }

    /// Adds one sample. A bin holds the average of the current visit, blended
    /// with what an earlier visit left. True when the bin's value changed.
    pub(super) fn record(&mut self, track: &str, bin: usize, level: u8) -> bool {
        if bin >= BINS {
            return false;
        }
        // Only a track that was really heard takes a place.
        match self.tracks.iter().position(|p| p.track == track) {
            Some(index) if index + 1 == self.tracks.len() => {}
            Some(index) => {
                let profile = self.tracks.remove(index);
                self.tracks.push(profile);
            }
            None => {
                if self.tracks.len() >= MAX_TRACKS {
                    self.tracks.remove(0);
                }
                self.tracks.push(Profile {
                    track: track.to_string(),
                    bins: vec![None; BINS],
                });
            }
        }
        let Some(profile) = self.tracks.last_mut() else {
            return false;
        };
        let pass = match &mut self.pass {
            Some(pass) if pass.track == track && pass.bin == bin => pass,
            slot => slot.insert(Pass {
                track: track.to_string(),
                bin,
                before: profile.bins[bin],
                sum: 0,
                count: 0,
            }),
        };
        pass.sum += u64::from(level.min(100));
        pass.count += 1;
        let mean = u32::try_from((pass.sum + pass.count / 2) / pass.count).unwrap_or(100);
        let value = pass.before.map_or(mean, |before| {
            (u32::from(before) * (100 - NEW_WEIGHT) + mean * NEW_WEIGHT + 50) / 100
        });
        let value = u8::try_from(value).ok();
        let changed = profile.bins[bin] != value;
        profile.bins[bin] = value;
        changed
    }

    /// The file text: track hashes and bins, no titles.
    pub(super) fn to_text(&self) -> String {
        serde_json::to_string(&json!({ "tracks": self.tracks })).unwrap_or_default()
    }

    /// Profiles from the file text; anything unusable is left out.
    fn from_text(text: &str) -> Self {
        let stored: Stored = serde_json::from_str(text).unwrap_or_default();
        let mut tracks: Vec<Profile> = stored
            .tracks
            .into_iter()
            .filter(|p| p.bins.len() == BINS && p.bins.iter().flatten().all(|level| *level <= 100))
            .collect();
        tracks.drain(..tracks.len().saturating_sub(MAX_TRACKS));
        Self { tracks, pass: None }
    }

    /// Reads the file; a missing or corrupt one is an empty start.
    pub(super) fn load(path: &Path) -> Self {
        let small = std::fs::metadata(path).is_ok_and(|meta| meta.len() <= MAX_FILE_BYTES);
        small
            .then(|| std::fs::read_to_string(path).ok())
            .flatten()
            .map(|text| Self::from_text(&text))
            .unwrap_or_default()
    }
}

/// Writes through a temporary file, then a rename.
pub(super) fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    let temp = PathBuf::from(temp);
    std::fs::write(&temp, text)
        .and_then(|()| std::fs::rename(&temp, path))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&temp);
        })
}

/// Profiles with their file and when it needs writing.
#[derive(Default)]
pub(super) struct Store {
    pub(super) profiles: Profiles,
    file: Option<PathBuf>,
    dirty: bool,
    saved: Option<Instant>,
}

impl Store {
    pub(super) fn open(file: Option<PathBuf>) -> Self {
        Self {
            profiles: file.as_deref().map(Profiles::load).unwrap_or_default(),
            file,
            dirty: false,
            saved: None,
        }
    }

    pub(super) fn record(&mut self, track: &str, bin: usize, level: u8) {
        self.dirty |= self.profiles.record(track, bin, level);
    }

    /// What to write now, if anything: changes are written when the track
    /// changes, else at most once a minute.
    pub(super) fn due(&mut self, track_changed: bool, now: Instant) -> Option<(PathBuf, String)> {
        let waiting = self
            .saved
            .is_some_and(|at| now.saturating_duration_since(at) < SAVE_EVERY);
        if !self.dirty || (waiting && !track_changed) {
            return None;
        }
        self.saved = Some(now);
        self.take()
    }

    /// The unwritten changes, regardless of time.
    fn take(&mut self) -> Option<(PathBuf, String)> {
        if !self.dirty {
            return None;
        }
        self.dirty = false;
        Some((self.file.clone()?, self.profiles.to_text()))
    }

    /// Writes what is unwritten now. A failure only costs the newest figures.
    pub(super) fn flush(&mut self) {
        if let Some((path, text)) = self.take()
            && write_atomic(&path, &text).is_err()
        {
            tracing::debug!("could not write the loudness profiles");
        }
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        self.flush();
    }
}

/// Decides when the current track's profile is published.
#[derive(Default)]
pub(super) struct Gate {
    last: Option<(String, Bins, Instant)>,
}

impl Gate {
    /// The topic value to publish now: at once for another track, at most every
    /// 4 s while bins change, and every 5 minutes so it does not expire.
    pub(super) fn update(
        &mut self,
        track: &str,
        title: &str,
        bins: Bins,
        now: Instant,
    ) -> Option<Value> {
        if let Some((last_track, last_bins, sent)) = &self.last
            && last_track == track
        {
            let age = now.saturating_duration_since(*sent);
            let wait = if *last_bins == bins {
                REFRESH_AFTER
            } else {
                PUBLISH_EVERY
            };
            if age < wait {
                return None;
            }
        }
        let value = json!({ "track": track, "title": title, "bins": bins });
        self.last = Some((track.to_string(), bins, now));
        Some(value)
    }
}

/// Whether an audio session's process belongs to the player with this
/// `SourceAppUserModelId`. A packaged app is matched by its package family;
/// another one by its program name (`chrome.exe` or `MSEdge`).
pub(super) fn process_matches(app_id: &str, image: &str, family: Option<&str>) -> bool {
    let app = app_id.to_ascii_lowercase();
    if app.is_empty() {
        return false;
    }
    if let Some((app_family, _)) = app.split_once('!') {
        return family.is_some_and(|family| family.eq_ignore_ascii_case(app_family));
    }
    let name = |text: &str| {
        let file = text.rsplit(['\\', '/']).next().unwrap_or(text);
        file.strip_suffix(".exe").unwrap_or(file).to_string()
    };
    let image = name(&image.to_ascii_lowercase());
    !image.is_empty() && name(&app) == image
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn temp_file(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("glance-levels-{tag}-{}.json", std::process::id()))
    }

    #[test]
    fn loudness_is_a_decibel_scale() {
        assert_eq!(loudness(1.0), 100);
        assert_eq!(loudness(2.0), 100);
        assert_eq!(loudness(0.0), 0);
        assert_eq!(loudness(-1.0), 0);
        assert_eq!(loudness(f32::NAN), 0);
        assert_eq!(loudness(0.001), 0);
        // -24 dB sits in the middle.
        assert_eq!(loudness(10f32.powf(-24.0 / 20.0)), 50);
    }

    #[test]
    fn positions_map_to_120_bins() {
        assert_eq!(bin_of(0, 120_000), 0);
        assert_eq!(bin_of(999, 120_000), 0);
        assert_eq!(bin_of(1000, 120_000), 1);
        assert_eq!(bin_of(119_999, 120_000), 119);
        assert_eq!(bin_of(120_000, 120_000), 119);
        assert_eq!(bin_of(u64::MAX, 1), 119);
    }

    #[test]
    fn a_visit_averages_and_a_later_one_blends() {
        let mut profiles = Profiles::default();
        assert_eq!(profiles.bins("a"), vec![None; BINS]);
        assert!(profiles.record("a", 3, 40));
        assert!(profiles.record("a", 3, 60));
        assert_eq!(profiles.bins("a")[3], Some(50));
        // Elsewhere, then back: 70 % old, 30 % new.
        profiles.record("a", 4, 10);
        profiles.record("a", 3, 100);
        assert_eq!(profiles.bins("a")[3], Some(65));
        profiles.record("a", 3, 100);
        assert_eq!(profiles.bins("a")[3], Some(65), "one blend per visit");
        assert_eq!(profiles.bins("a")[4], Some(10), "nothing is cleared");
        assert!(!profiles.record("a", BINS, 1));
    }

    #[test]
    fn the_least_recently_heard_track_is_forgotten() {
        let mut profiles = Profiles::default();
        for n in 0..MAX_TRACKS {
            profiles.record(&n.to_string(), 0, 1);
        }
        profiles.record("0", 1, 1);
        profiles.record("new", 0, 1);
        assert_eq!(profiles.tracks.len(), MAX_TRACKS);
        assert_eq!(profiles.bins("0")[0], Some(1));
        assert_eq!(profiles.bins("1")[0], None);
    }

    #[test]
    fn the_file_round_trips_and_bad_ones_start_empty() {
        let path = temp_file("round");
        let _ = std::fs::remove_file(&path);
        assert!(Profiles::load(&path).tracks.is_empty(), "missing");
        let mut store = Store::open(Some(path.clone()));
        store.record("abc", 5, 77);
        store.flush();
        assert_eq!(Profiles::load(&path).bins("abc")[5], Some(77));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("title"));
        for bad in [
            "not json",
            "{}",
            r#"{"tracks":[{"track":"a","bins":[1]}]}"#,
            r#"{"tracks":[{"track":"a","bins":[300]}]}"#,
        ] {
            std::fs::write(&path, bad).unwrap();
            assert!(Profiles::load(&path).tracks.is_empty(), "{bad}");
        }
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn writes_are_spaced_except_on_a_track_change() {
        let mut store = Store::default();
        store.file = Some(temp_file("spaced"));
        let start = Instant::now();
        assert!(store.due(true, start).is_none(), "nothing to write");
        store.record("a", 0, 1);
        assert!(store.due(false, start).is_some());
        store.record("a", 1, 1);
        assert!(store.due(false, start + SAVE_EVERY / 2).is_none());
        assert!(store.due(true, start + SAVE_EVERY / 2).is_some());
        store.record("a", 2, 1);
        assert!(store.due(false, start + SAVE_EVERY * 2).is_some());
        assert!(store.due(false, start + SAVE_EVERY * 4).is_none());
        store.file = None;
    }

    #[test]
    fn publishing_is_throttled() {
        let mut gate = Gate::default();
        let start = Instant::now();
        let empty = vec![None; BINS];
        let first = gate.update("a", "Song", empty.clone(), start).unwrap();
        assert_eq!(first["track"], "a");
        assert_eq!(first["title"], "Song");
        assert_eq!(first["bins"].as_array().unwrap().len(), BINS);
        assert!(first["bins"][0].is_null());
        let mut heard = empty.clone();
        heard[0] = Some(9);
        let second = Duration::from_secs(1);
        assert!(
            gate.update("a", "Song", heard.clone(), start + second)
                .is_none()
        );
        let at = start + PUBLISH_EVERY;
        assert!(gate.update("a", "Song", heard.clone(), at).is_some());
        assert!(
            gate.update("a", "Song", heard.clone(), at + PUBLISH_EVERY * 9)
                .is_none()
        );
        assert!(
            gate.update("a", "Song", heard.clone(), at + REFRESH_AFTER)
                .is_some()
        );
        assert!(
            gate.update("b", "Other", empty, at + REFRESH_AFTER)
                .is_some(),
            "another track at once"
        );
    }

    #[test]
    fn processes_are_matched_to_players() {
        assert!(process_matches("chrome.exe", r"C:\x\Chrome.exe", None));
        assert!(process_matches("MSEdge", r"C:\x\msedge.exe", None));
        assert!(process_matches("Spotify.exe", "Spotify.exe", None));
        let apple = "AppleInc.AppleMusicWin_nzyj5cx40ttqa!App";
        assert!(process_matches(
            apple,
            "x.exe",
            Some("AppleInc.AppleMusicWin_nzyj5cx40ttqa")
        ));
        assert!(!process_matches(apple, "AppleMusic.exe", None));
        assert!(!process_matches("308046B0AF4A39CB", "firefox.exe", None));
        assert!(!process_matches("", "", None));
        assert!(!process_matches("chrome.exe", "discord.exe", None));
    }
}
