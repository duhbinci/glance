//! `OpenAI` Codex usage module, shared by every OS.
//!
//! Publishes topic `ai.codex`:
//! `{"label":"Codex","at":0,"meters":[{"minutes":300,"pct":23.5,"resetsAt":0}]}`.
//! The figures come from the `rate_limits` object of the `token_count` events
//! that the Codex CLI writes to its session transcripts
//! (`sessions/YYYY/MM/DD/rollout-*.jsonl`). Transcripts are private: only the
//! window lengths, percentages, reset times and the event time leave this
//! module, and `auth.json` is never read.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use glance_protocol::{Ident, Module as ModuleInfo, Topic};
use serde_json::{Value, json};
use tokio::time::Instant;

use super::github::parse_timestamp_ms;
use super::refresh::ChangeTracker;
use crate::module::{ActionPermission, BoxFuture, Module, ModuleContext};

const CODEX_USAGE_TOPIC: &str = "ai.codex";
/// The transcripts are looked at at this interval while a phone subscribes.
const READ_INTERVAL: Duration = Duration::from_secs(30);
/// How long the phone keeps the last published value.
const CODEX_USAGE_TTL: Duration = Duration::from_secs(600);
/// A reading older than this says nothing about now (the free plan window is
/// 30 days).
const MAX_AGE_MS: u64 = 31 * 86_400_000;
/// A reset may be this much further away than its window is long.
const RESET_SLACK_MS: u64 = 86_400_000;
/// Longest window believed (366 days).
const MAX_WINDOW_MINUTES: u64 = 366 * 24 * 60;
/// Clock skew tolerated between the line's time and this computer.
const CLOCK_SLACK_MS: u64 = 60_000;
/// Newest day folders looked at; a resumed session stays in its first day.
const MAX_DAY_DIRS: usize = 14;
/// Most recently modified transcripts read.
const MAX_FILES: usize = 20;
/// Most bytes read from the end of one transcript.
const MAX_TAIL_BYTES: u64 = 4 * 1024 * 1024;
/// Size of one backwards read.
const CHUNK_BYTES: u64 = 64 * 1024;

/// Configuration for the Codex usage module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodexUsageConfig {
    /// Session folder; `None` uses `$CODEX_HOME/sessions` or `~/.codex/sessions`.
    pub sessions_dir: Option<PathBuf>,
    /// Label shown on the phone with the figures.
    pub label: String,
}

impl Default for CodexUsageConfig {
    fn default() -> Self {
        Self {
            sessions_dir: None,
            label: "Codex".to_string(),
        }
    }
}

/// Codex usage module.
pub struct CodexUsageModule {
    config: CodexUsageConfig,
    dir: Option<PathBuf>,
    info: ModuleInfo,
    topic: Topic,
}

/// `$CODEX_HOME/sessions`, else `.codex/sessions` in the user's home.
fn default_dir() -> Option<PathBuf> {
    let set = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    let home = match set("CODEX_HOME") {
        Some(home) => PathBuf::from(home),
        None => {
            let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
            PathBuf::from(set(name)?).join(".codex")
        }
    };
    Some(home.join("sessions"))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}

impl CodexUsageModule {
    /// Creates the module with the default folder and label.
    pub fn new() -> Result<Self, &'static str> {
        Self::with_config(CodexUsageConfig::default())
    }

    /// Creates the module from config. The folder does not have to exist yet.
    pub fn with_config(config: CodexUsageConfig) -> Result<Self, &'static str> {
        let id = Ident::parse("codex_usage").map_err(|_| "invalid codex_usage module id")?;
        let topic = Topic::parse(CODEX_USAGE_TOPIC).map_err(|_| "invalid ai.codex topic")?;
        let info = ModuleInfo {
            id,
            topics: vec![topic.clone()],
            actions: Vec::new(),
        };
        let dir = config.sessions_dir.clone().or_else(default_dir);
        Ok(Self {
            config,
            dir,
            info,
            topic,
        })
    }

    /// Returns the configured label.
    pub fn label(&self) -> &str {
        &self.config.label
    }

    /// Returns the resolved session folder, if there is one.
    pub fn sessions_dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }
}

impl Module for CodexUsageModule {
    fn info(&self) -> ModuleInfo {
        self.info.clone()
    }

    fn action_permission(&self) -> ActionPermission {
        ActionPermission::Actions
    }

    fn run(&self, ctx: ModuleContext) -> BoxFuture<'_, ()> {
        let topic = self.topic.clone();
        let dir = self.dir.clone();
        let label = self.config.label.clone();
        Box::pin(async move {
            let Some(dir) = dir else {
                return;
            };
            let mut scanner = Scanner::new(dir);
            loop {
                ctx.wanted(&topic).await;
                let mut tracker = ChangeTracker::default();
                while ctx.is_wanted(&topic) {
                    let scan = tokio::task::spawn_blocking(move || {
                        let reading = scanner.scan(now_ms());
                        (scanner, reading)
                    });
                    // Only a panic or a runtime shutdown ends up here.
                    let Ok((returned, reading)) = scan.await else {
                        return;
                    };
                    scanner = returned;
                    let value = reading.map(|reading| reading.to_value(&label));
                    if let Some(value) = tracker.update(value, Instant::now()) {
                        ctx.publish(&topic, value, CODEX_USAGE_TTL);
                    }
                    tokio::time::sleep(READ_INTERVAL).await;
                }
            }
        })
    }
}

/// One rate limit window.
#[derive(Clone, Debug, PartialEq)]
struct Meter {
    minutes: u64,
    pct: f64,
    resets_at: u64,
}

/// The windows of one `token_count` line.
#[derive(Clone, Debug, PartialEq)]
struct Reading {
    at: u64,
    meters: Vec<Meter>,
}

impl Reading {
    fn is_stale(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.at) > MAX_AGE_MS
    }

    fn to_value(&self, label: &str) -> Value {
        let meters: Vec<Value> = self
            .meters
            .iter()
            .map(|meter| {
                json!({
                    "minutes": meter.minutes,
                    "pct": meter.pct,
                    "resetsAt": meter.resets_at,
                })
            })
            .collect();
        json!({ "label": label, "at": self.at, "meters": meters })
    }
}

/// The `rate_limits` object of a `token_count` event, wherever it is nested.
/// Objects outside such an event (tool output, for one) do not count.
fn rate_limits(value: &Value, in_event: bool) -> Option<&Value> {
    match value {
        Value::Object(map) => {
            let in_event = in_event || value["type"] == "token_count";
            if in_event && let Some(found) = map.get("rate_limits").filter(|v| v.is_object()) {
                return Some(found);
            }
            map.values().find_map(|child| rate_limits(child, in_event))
        }
        Value::Array(items) => items.iter().find_map(|child| rate_limits(child, in_event)),
        _ => None,
    }
}

/// One validated window, or None when it is null or not believable. `line_ms`
/// is the line's time, for the older relative reset form.
fn meter(value: &Value, line_ms: u64, now_ms: u64) -> Option<Meter> {
    let pct = value["used_percent"].as_f64().filter(|pct| *pct >= 0.0)?;
    let minutes = value["window_minutes"]
        .as_u64()
        .filter(|minutes| (1..=MAX_WINDOW_MINUTES).contains(minutes))?;
    let resets_at = match value["resets_at"].as_u64() {
        Some(seconds) => seconds.checked_mul(1000)?,
        None => {
            let seconds = value["resets_in_seconds"].as_u64()?;
            line_ms.checked_add(seconds.checked_mul(1000)?)?
        }
    };
    let latest = now_ms
        .saturating_add(minutes * 60_000)
        .saturating_add(RESET_SLACK_MS);
    if resets_at == 0 || resets_at > latest {
        return None;
    }
    Some(Meter {
        minutes,
        pct: (pct.min(100.0) * 10.0).round() / 10.0,
        resets_at,
    })
}

/// The reading of one transcript line, if it has a usable one. Its age is not
/// checked here.
fn parse_line(line: &[u8], now_ms: u64) -> Option<Reading> {
    const KEY: &[u8] = b"\"rate_limits\"";
    if !line.windows(KEY.len()).any(|window| window == KEY) {
        return None;
    }
    let value: Value = serde_json::from_str(&String::from_utf8_lossy(line)).ok()?;
    let limits = rate_limits(&value, false)?;
    // `codex_<name>` is the separate limit of one model, not the plan's.
    if limits["limit_id"]
        .as_str()
        .is_some_and(|id| id.starts_with("codex_"))
    {
        return None;
    }
    let at = u64::try_from(parse_timestamp_ms(value["timestamp"].as_str()?)?).ok()?;
    if at > now_ms.saturating_add(CLOCK_SLACK_MS) {
        return None;
    }
    let mut meters: Vec<Meter> = ["primary", "secondary"]
        .iter()
        .filter_map(|name| meter(&limits[*name], at, now_ms))
        .collect();
    meters.sort_by_key(|meter| meter.minutes);
    meters.dedup_by_key(|meter| meter.minutes);
    if meters.is_empty() {
        return None;
    }
    Some(Reading {
        at: at.min(now_ms),
        meters,
    })
}

/// Calls `visit` with the lines of `source`, last first, reading backwards in
/// chunks of `chunk` bytes and at most `limit` bytes in all, until it returns a
/// value. A line cut off by the limit is not visited.
fn scan_backwards<R: Read + Seek, T>(
    source: &mut R,
    chunk: u64,
    limit: u64,
    mut visit: impl FnMut(&[u8]) -> Option<T>,
) -> std::io::Result<Option<T>> {
    let mut position = source.seek(SeekFrom::End(0))?;
    let lowest = position.saturating_sub(limit);
    // Pieces of the line whose start is not read yet, last piece first.
    let mut pending: Vec<Vec<u8>> = Vec::new();
    let join = |head: &[u8], pending: &mut Vec<Vec<u8>>| {
        let mut line = head.to_vec();
        for piece in pending.drain(..).rev() {
            line.extend_from_slice(&piece);
        }
        line
    };
    while position > lowest {
        let size = chunk.max(1).min(position - lowest);
        position -= size;
        source.seek(SeekFrom::Start(position))?;
        let mut buffer = vec![0; usize::try_from(size).unwrap_or(0)];
        source.read_exact(&mut buffer)?;
        let mut end = buffer.len();
        while let Some(newline) = buffer[..end].iter().rposition(|byte| *byte == b'\n') {
            let line = join(&buffer[newline + 1..end], &mut pending);
            if let Some(found) = visit(&line) {
                return Ok(Some(found));
            }
            end = newline;
        }
        buffer.truncate(end);
        pending.push(buffer);
    }
    // What is left starts a line only at the start of the file, or right after a
    // newline that sits just before the limit.
    let whole = position == 0 || {
        let mut before = [0];
        source.seek(SeekFrom::Start(position - 1))?;
        source.read_exact(&mut before)?;
        before[0] == b'\n'
    };
    if whole {
        return Ok(visit(&join(&[], &mut pending)));
    }
    Ok(None)
}

/// The last usable reading of one transcript. Lines are in time order, so the
/// search ends at the first one that is too old.
fn read_file(path: &Path, now_ms: u64) -> Option<Reading> {
    let mut file = File::open(path).ok()?;
    scan_backwards(&mut file, CHUNK_BYTES, MAX_TAIL_BYTES, |line| {
        parse_line(line, now_ms)
    })
    .ok()
    .flatten()
    .filter(|reading| !reading.is_stale(now_ms))
}

/// Sub-folders of `dir` with all-digit names, newest first.
fn numbered_dirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            !name.is_empty()
                && name.bytes().all(|byte| byte.is_ascii_digit())
                && entry.file_type().is_ok_and(|kind| kind.is_dir())
        })
        .map(|entry| entry.path())
        .collect();
    dirs.sort_unstable_by(|a, b| b.cmp(a));
    dirs
}

/// A transcript and what tells whether it changed.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Candidate {
    modified: SystemTime,
    len: u64,
    path: PathBuf,
}

/// The most recently modified transcripts of the newest day folders.
fn candidates(root: &Path) -> Vec<Candidate> {
    let days = numbered_dirs(root)
        .into_iter()
        .flat_map(|year| numbered_dirs(&year))
        .flat_map(|month| numbered_dirs(&month))
        .take(MAX_DAY_DIRS);
    let mut found = Vec::new();
    for day in days {
        let Ok(entries) = std::fs::read_dir(day) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !name.starts_with("rollout-") || !name.ends_with(".jsonl") {
                continue;
            }
            let path = entry.path();
            // Not the folder entry's copy: on Windows that lags behind for a
            // file that is still being written.
            let Ok(metadata) = std::fs::metadata(&path) else {
                continue;
            };
            let Ok(modified) = metadata.modified() else {
                continue;
            };
            if metadata.is_file() {
                found.push(Candidate {
                    modified,
                    len: metadata.len(),
                    path,
                });
            }
        }
    }
    found.sort_unstable_by(|a, b| b.modified.cmp(&a.modified).then(b.path.cmp(&a.path)));
    found.truncate(MAX_FILES);
    found
}

/// The newest reading among `files`, which are ordered newest first. A file
/// last written before the best reading so far cannot hold a newer one.
fn newest_reading(files: &[Candidate], now_ms: u64) -> Option<Reading> {
    let mut best: Option<Reading> = None;
    for file in files {
        let modified = file
            .modified
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        if best
            .as_ref()
            .is_some_and(|best| best.at >= modified.saturating_add(CLOCK_SLACK_MS))
        {
            break;
        }
        if let Some(reading) = read_file(&file.path, now_ms)
            && best.as_ref().is_none_or(|best| reading.at > best.at)
        {
            best = Some(reading);
        }
    }
    best
}

/// Looks for the latest reading, reading files again only after a change.
struct Scanner {
    root: PathBuf,
    newest: Option<Candidate>,
    reading: Option<Reading>,
}

impl Scanner {
    fn new(root: PathBuf) -> Self {
        Self {
            root,
            newest: None,
            reading: None,
        }
    }

    fn scan(&mut self, now_ms: u64) -> Option<Reading> {
        let files = candidates(&self.root);
        if files.first() != self.newest.as_ref() {
            self.reading = newest_reading(&files, now_ms);
            self.newest = files.into_iter().next();
        }
        self.reading
            .clone()
            .filter(|reading| !reading.is_stale(now_ms))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::io::{Cursor, Write};
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    const NOW: u64 = 1_798_000_000_000;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "glance-codex-usage-{}-{}-{}",
                std::process::id(),
                now_ms(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        /// Writes a transcript into `day` with a modification time.
        fn rollout(&self, day: &str, name: &str, text: &str, modified_ms: u64) -> PathBuf {
            let dir = self.0.join(day);
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join(format!("rollout-{name}.jsonl"));
            std::fs::write(&path, text).unwrap();
            set_modified(&path, modified_ms);
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn set_modified(path: &Path, ms: u64) {
        let file = File::options().write(true).open(path).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_millis(ms))
            .unwrap();
    }

    /// RFC 3339 text for `ms`.
    fn stamp(ms: u64) -> String {
        let seconds = ms / 1000;
        let days = i64::try_from(seconds / 86_400).unwrap();
        // Civil date from days since the epoch.
        let z = days + 719_468;
        let era = z / 146_097;
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i64::from(month <= 2);
        format!(
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
            seconds / 3600 % 24,
            seconds / 60 % 60,
            seconds % 60,
            ms % 1000
        )
    }

    fn window(pct: f64, minutes: u64, resets_ms: u64) -> Value {
        json!({ "used_percent": pct, "window_minutes": minutes, "resets_at": resets_ms / 1000 })
    }

    fn line(at: u64, primary: &Value, secondary: &Value) -> String {
        json!({
            "timestamp": stamp(at),
            "type": "event_msg",
            "payload": {
                "type": "token_count",
                "info": { "secret": "prompt text" },
                "rate_limits": {
                    "limit_id": "codex",
                    "primary": primary,
                    "secondary": secondary,
                    "plan_type": "free",
                    "credits": { "balance": "5" },
                },
            },
        })
        .to_string()
    }

    fn simple(at: u64, pct: f64) -> String {
        line(at, &window(pct, 300, NOW + 3_600_000), &Value::Null) + "\n"
    }

    fn parsed(text: &str) -> Option<Reading> {
        parse_line(text.as_bytes(), NOW)
    }

    fn pct(reading: Option<Reading>) -> f64 {
        reading.unwrap().meters[0].pct
    }

    #[test]
    fn module_metadata_and_config() {
        let module = CodexUsageModule::new().unwrap();
        let info = module.info();
        assert_eq!(info.id.as_str(), "codex_usage");
        assert_eq!(info.topics.len(), 1);
        assert_eq!(info.topics[0].as_str(), "ai.codex");
        assert!(info.actions.is_empty());
        assert_eq!(module.label(), "Codex");

        let configured = CodexUsageModule::with_config(CodexUsageConfig {
            sessions_dir: Some(PathBuf::from("sessions")),
            label: "work".to_string(),
        })
        .unwrap();
        assert_eq!(configured.label(), "work");
        assert_eq!(configured.sessions_dir(), Some(Path::new("sessions")));
    }

    #[test]
    fn both_reset_forms_are_read() {
        let absolute = line(
            NOW - 1000,
            &window(10.0, 10080, NOW + 5_000_000),
            &window(23.46, 300, NOW + 60_000),
        );
        assert_eq!(
            parsed(&absolute).unwrap().to_value("Codex"),
            json!({
                "label": "Codex",
                "at": NOW - 1000,
                "meters": [
                    { "minutes": 300, "pct": 23.5, "resetsAt": NOW + 60_000 },
                    { "minutes": 10080, "pct": 10.0, "resetsAt": NOW + 5_000_000 },
                ],
            }),
            "sorted by window, and nothing else leaves"
        );
        let relative =
            json!({ "used_percent": 5, "window_minutes": 300, "resets_in_seconds": 120 });
        let reading = parsed(&line(NOW - 1000, &relative, &Value::Null)).unwrap();
        assert_eq!(reading.meters[0].resets_at, NOW - 1000 + 120_000);
    }

    #[test]
    fn null_windows_and_foreign_objects_are_skipped() {
        assert!(parsed(&line(NOW, &Value::Null, &Value::Null)).is_none());
        let one = line(NOW, &Value::Null, &window(1.0, 43200, NOW + 1000));
        assert_eq!(parsed(&one).unwrap().meters.len(), 1);
        let mine = simple(NOW, 1.0);
        assert!(parsed(&mine.replace("token_count", "tool_output")).is_none());
        assert!(parsed(&mine.replace("\"codex\"", "\"codex_other\"")).is_none());
        assert!(parsed(&mine.replace("\"timestamp\"", "\"time\"")).is_none());
        assert!(parsed("{\"rate_limits\": broken").is_none());
    }

    #[test]
    fn percentages_are_clamped_and_bad_windows_dropped() {
        assert!((pct(parsed(&simple(NOW, 130.0))) - 100.0).abs() < f64::EPSILON);
        assert!(parsed(&simple(NOW, -1.0)).is_none());
        for bad in [
            json!({ "used_percent": "5", "window_minutes": 300, "resets_at": NOW / 1000 }),
            json!({ "used_percent": 5, "window_minutes": 0, "resets_at": NOW / 1000 }),
            json!({ "used_percent": 5, "resets_at": NOW / 1000 }),
            json!({ "used_percent": 5, "window_minutes": 300 }),
            json!({ "used_percent": 5, "window_minutes": 300, "resets_at": 0 }),
            json!({ "used_percent": 5, "window_minutes": 300, "resets_at": u64::MAX }),
        ] {
            assert!(parsed(&line(NOW, &bad, &Value::Null)).is_none(), "{bad}");
        }
    }

    #[test]
    fn stale_and_future_values_are_rejected() {
        let limit = 300 * 60_000 + RESET_SLACK_MS;
        let reset = |at: u64| line(NOW, &window(1.0, 300, at), &Value::Null);
        assert!(parsed(&reset(NOW + limit)).is_some());
        assert!(parsed(&reset(NOW + limit + 1000)).is_none());
        assert!(parsed(&reset(NOW - 86_400_000)).is_some(), "past is kept");
        assert_eq!(parsed(&simple(NOW + 30_000, 1.0)).unwrap().at, NOW);
        assert!(parsed(&simple(NOW + 61_000, 1.0)).is_none());

        let dir = TempDir::new();
        let path = dir.rollout("d", "a", &simple(NOW - MAX_AGE_MS, 1.0), NOW);
        assert!(read_file(&path, NOW).is_some());
        assert!(read_file(&path, NOW + 1).is_none());
    }

    #[test]
    fn lines_come_back_whole_across_chunk_boundaries() {
        let text = "first\nsecond line\n\nthird\r\nlast";
        for chunk in 1..=text.len() as u64 + 1 {
            let mut seen = Vec::new();
            scan_backwards(&mut Cursor::new(text), chunk, 1000, |line| {
                seen.push(String::from_utf8(line.to_vec()).unwrap());
                None::<()>
            })
            .unwrap();
            assert_eq!(
                seen,
                ["last", "third\r", "", "second line", "first"],
                "chunk {chunk}"
            );
        }
    }

    #[test]
    fn the_byte_limit_drops_only_a_cut_line() {
        let lines = |limit: u64| {
            let mut seen = Vec::new();
            scan_backwards(&mut Cursor::new("abc\ndef\nghi"), 2, limit, |line| {
                seen.push(line.to_vec());
                None::<()>
            })
            .unwrap();
            seen
        };
        assert_eq!(lines(6), [b"ghi".to_vec()]);
        assert_eq!(lines(7), [b"ghi".to_vec(), b"def".to_vec()]);
        assert_eq!(lines(0).len(), 0);
    }

    #[test]
    fn partial_last_line_and_bad_bytes_are_tolerated() {
        let dir = TempDir::new();
        let path = dir.rollout("d", "a", &simple(NOW, 7.0), NOW);
        let mut file = File::options().append(true).open(&path).unwrap();
        file.write_all(b"\xff\xfe\n{\"payload\":{\"rate_limits\"")
            .unwrap();
        drop(file);
        assert!((pct(read_file(&path, NOW)) - 7.0).abs() < f64::EPSILON);
        assert!(read_file(&dir.0.join("missing"), NOW).is_none());
    }

    #[test]
    fn a_reading_far_back_in_a_big_file_is_found() {
        let dir = TempDir::new();
        let filler = format!("{{\"text\":\"{}\"}}\n", "x".repeat(200_000));
        let empty = line(NOW, &Value::Null, &Value::Null) + "\n";
        let text = simple(NOW - 5000, 9.0) + &filler + &empty;
        let path = dir.rollout("d", "a", &text, NOW);
        assert!((pct(read_file(&path, NOW)) - 9.0).abs() < f64::EPSILON);
    }

    #[test]
    fn the_newest_reading_wins_across_day_folders() {
        let dir = TempDir::new();
        // A session resumed today sits in an old day folder.
        dir.rollout("2026/11/30", "old", &simple(NOW - 1000, 40.0), NOW - 1000);
        // Written last, but with an older reading.
        dir.rollout("2026/12/20", "new", &simple(NOW - 9000, 10.0), NOW);
        dir.rollout("2026/12/20", "none", "{}\n", NOW + 1);
        dir.rollout("notes/12/20", "ignored", &simple(NOW, 99.0), NOW);
        let reading = Scanner::new(dir.0.clone()).scan(NOW);
        assert!((pct(reading) - 40.0).abs() < f64::EPSILON);
    }

    #[test]
    fn only_the_newest_day_folders_and_files_are_looked_at() {
        let dir = TempDir::new();
        for day in 1..=MAX_DAY_DIRS + 1 {
            dir.rollout(&format!("2026/12/{day:02}"), "a", "{}\n", NOW);
        }
        let found = candidates(&dir.0);
        assert_eq!(found.len(), MAX_DAY_DIRS);
        assert!(
            found
                .iter()
                .all(|c| !c.path.starts_with(dir.0.join("2026/12/01")))
        );
        for n in 0..MAX_FILES {
            dir.rollout("2026/12/15", &format!("b{n}"), "{}\n", NOW);
        }
        assert_eq!(candidates(&dir.0).len(), MAX_FILES);
    }

    #[test]
    fn unchanged_files_are_not_read_again() {
        let dir = TempDir::new();
        let mut scanner = Scanner::new(dir.0.join("sessions"));
        assert!(scanner.scan(NOW).is_none(), "no folder yet");

        let day = "sessions/2026/12/20";
        let path = dir.rollout(day, "a", &simple(NOW, 11.0), NOW);
        assert!((pct(scanner.scan(NOW)) - 11.0).abs() < f64::EPSILON);
        // Same length and time, so the new content goes unnoticed.
        std::fs::write(&path, simple(NOW, 22.0)).unwrap();
        set_modified(&path, NOW);
        assert!((pct(scanner.scan(NOW)) - 11.0).abs() < f64::EPSILON);
        set_modified(&path, NOW + 1000);
        assert!((pct(scanner.scan(NOW)) - 22.0).abs() < f64::EPSILON);
        assert!(
            scanner.scan(NOW + MAX_AGE_MS + 1).is_none(),
            "cache ages out"
        );
    }

    #[tokio::test]
    async fn run_publishes_a_labeled_reading_when_subscribed() {
        let dir = TempDir::new();
        let at = now_ms() - 1000;
        let text = line(at, &window(42.0, 300, at + 3_600_000), &Value::Null);
        dir.rollout("2026/12/20", "a", &text, at);
        let module = CodexUsageModule::with_config(CodexUsageConfig {
            sessions_dir: Some(dir.0.clone()),
            label: "work".to_string(),
        })
        .unwrap();
        let (hub, mut runtimes) = crate::module::Hub::new(vec![Box::new(module)]).unwrap();
        let topic = Topic::parse("ai.codex").unwrap();
        let (id, _) = hub.register_subscriber(std::slice::from_ref(&topic));
        let (module, ctx) = runtimes.pop().unwrap();
        let task = tokio::spawn(async move { module.run(ctx).await });

        let mut sent = std::collections::HashMap::new();
        let mut updates = Vec::new();
        for _ in 0..200 {
            updates = hub.pending_updates(
                std::slice::from_ref(&topic),
                &mut sent,
                true,
                Instant::now(),
            );
            if !updates.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].value["label"], "work");
        assert_eq!(updates[0].value["meters"][0]["pct"], 42.0);
        task.abort();
        hub.remove_subscriber(id);
    }
}
