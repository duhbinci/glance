//! How much Claude Code, Codex and OpenCode were used in the last days, shared by every OS.
//!
//! Publishes topic `ai.activity`:
//! `{"day":"2026-12-29","tools":[{"id":"claude","days":[[written,read,replies,sessions],…]}],
//! "models":[{"id":"claude-opus-5-6","written":0}]}`. `days` holds [`DAYS`] entries in this
//! computer's time zone, oldest first; the last one is `day`. `written` are output tokens, `read`
//! are input tokens including cached ones.
//!
//! Each tool is a [`Source`]: it knows where the tool keeps its sessions and how to read the new
//! answers from them. A tool that was not used, or is not installed, is left out. Claude Code and
//! Codex write transcripts, OpenCode a database. Sessions are private: only counts and model ids
//! leave this module.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use glance_protocol::{Ident, Module as ModuleInfo, Topic};
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::opencode;
use super::refresh::ChangeTracker;
use crate::module::{ActionPermission, BoxFuture, Module, ModuleContext};

const ACTIVITY_TOPIC: &str = "ai.activity";
/// Days published, today included.
pub const DAYS: usize = 7;
/// The transcripts are looked at at this interval while a phone subscribes.
const READ_INTERVAL: Duration = Duration::from_secs(30);
/// How long the phone keeps the last published value.
const ACTIVITY_TTL: Duration = Duration::from_secs(600);
/// Transcripts not written for this long hold nothing from the published days.
const MAX_FILE_AGE: Duration = Duration::from_secs(8 * 86_400);
/// Folder levels searched below a transcript folder.
const MAX_DEPTH: usize = 6;
/// Most recently written transcripts read per tool.
const MAX_FILES: usize = 2_000;
/// Replies remembered at most.
const MAX_REPLIES: usize = 500_000;
/// Models published, the busiest first.
const MAX_MODELS: usize = 4;

/// Folders with the transcripts; `None` uses each tool's own default.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AiActivityConfig {
    /// Claude Code folder; the default is `$CLAUDE_CONFIG_DIR/projects` or `~/.claude/projects`.
    pub claude_dir: Option<PathBuf>,
    /// Codex folder; the default is `$CODEX_HOME/sessions` or `~/.codex/sessions`.
    pub codex_dir: Option<PathBuf>,
    /// OpenCode's data folder; the default is `$XDG_DATA_HOME/opencode` or
    /// `~/.local/share/opencode`.
    pub opencode_dir: Option<PathBuf>,
}

/// Activity module for all the coding tools.
pub struct AiActivityModule {
    config: AiActivityConfig,
    info: ModuleInfo,
    topic: Topic,
}

impl AiActivityModule {
    /// Creates the module. The folders do not have to exist yet.
    pub fn new(config: AiActivityConfig) -> Result<Self, &'static str> {
        let id = Ident::parse("ai_activity").map_err(|_| "invalid ai_activity module id")?;
        let topic = Topic::parse(ACTIVITY_TOPIC).map_err(|_| "invalid ai.activity topic")?;
        let info = ModuleInfo {
            id,
            topics: vec![topic.clone()],
            actions: Vec::new(),
        };
        let claude_dir = config
            .claude_dir
            .or_else(|| tool_dir("CLAUDE_CONFIG_DIR", ".claude", "projects"));
        let codex_dir = config
            .codex_dir
            .or_else(|| tool_dir("CODEX_HOME", ".codex", "sessions"));
        let opencode_dir = config.opencode_dir.or_else(opencode::default_data_dir);
        Ok(Self {
            config: AiActivityConfig {
                claude_dir,
                codex_dir,
                opencode_dir,
            },
            info,
            topic,
        })
    }
}

/// `$variable/leaf`, else `home/leaf` in the user's home.
fn tool_dir(variable: &str, home: &str, leaf: &str) -> Option<PathBuf> {
    let set = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    let user = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let base = set(variable)
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(set(user)?).join(home)))?;
    Some(base.join(leaf))
}

impl Module for AiActivityModule {
    fn info(&self) -> ModuleInfo {
        self.info.clone()
    }

    fn action_permission(&self) -> ActionPermission {
        ActionPermission::Actions
    }

    fn run(&self, ctx: ModuleContext) -> BoxFuture<'_, ()> {
        let topic = self.topic.clone();
        let mut scanner = Scanner::new(&self.config);
        Box::pin(async move {
            loop {
                ctx.wanted(&topic).await;
                let mut tracker = ChangeTracker::default();
                while ctx.is_wanted(&topic) {
                    let scan = tokio::task::spawn_blocking(move || {
                        let value = scanner.scan(Timestamp::now(), &TimeZone::system());
                        (scanner, value)
                    });
                    // Only a panic or a runtime shutdown ends up here.
                    let Ok((returned, value)) = scan.await else {
                        return;
                    };
                    scanner = returned;
                    if let Some(value) = tracker.update(value, Instant::now()) {
                        ctx.publish(&topic, value, ACTIVITY_TTL);
                    }
                    tokio::time::sleep(READ_INTERVAL).await;
                }
            }
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Tool {
    Claude,
    Codex,
    Opencode,
}

impl Tool {
    fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Opencode => "opencode",
        }
    }
}

/// One answer of a model.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Reply {
    day: Date,
    tool: Tool,
    session: u64,
    model: String,
    written: u64,
    read: u64,
}

/// How far a transcript was read, and what later lines need from earlier ones.
#[derive(Clone, Debug, Default)]
struct Progress {
    offset: u64,
    /// Codex names the model once per turn.
    model: String,
    /// Codex repeats a count that did not change.
    total: u64,
}

/// Where one tool keeps its sessions.
trait Source: Send {
    /// Calls `add` with every answer that is new or changed since the last call, by message.
    /// Answers from before `oldest` may be left out.
    fn read(&mut self, oldest: SystemTime, zone: &TimeZone, add: &mut dyn FnMut(u64, Reply));
}

/// Transcript files with one JSON value per line.
struct Transcripts {
    tool: Tool,
    root: PathBuf,
    files: HashMap<PathBuf, Progress>,
}

impl Transcripts {
    fn new(tool: Tool, root: PathBuf) -> Self {
        Self {
            tool,
            root,
            files: HashMap::new(),
        }
    }
}

impl Source for Transcripts {
    fn read(&mut self, oldest: SystemTime, zone: &TimeZone, add: &mut dyn FnMut(u64, Reply)) {
        let mut seen = HashSet::new();
        for path in transcripts(&self.root, oldest) {
            let progress = self.files.entry(path.clone()).or_default();
            // A file that cannot be read now is tried again on the next scan.
            let _ = read_new_lines(&path, progress, |line, progress| {
                let found = match self.tool {
                    Tool::Claude => claude_reply(line, zone),
                    Tool::Codex => codex_reply(line, progress, hash(&path), zone),
                    Tool::Opencode => None,
                };
                if let Some((key, reply)) = found {
                    add(key, reply);
                }
            });
            seen.insert(path);
        }
        self.files.retain(|path, _| seen.contains(path));
    }
}

/// OpenCode's database.
struct OpencodeDatabase {
    path: PathBuf,
    /// When the newest row read so far was written, in Unix milliseconds.
    read_until: i64,
}

impl OpencodeDatabase {
    /// Rows are read in time order, so after an error the rest follows on the next scan.
    fn read_new(
        &mut self,
        oldest_ms: i64,
        zone: &TimeZone,
        add: &mut dyn FnMut(u64, Reply),
    ) -> rusqlite::Result<()> {
        let connection = opencode::open(&self.path)?;
        // Rows of the same millisecond are read again; they count once by their id.
        let mut statement = connection.prepare(
            "SELECT id, session_id, time_created, time_updated, \
             json_extract(data, '$.model.id'), \
             json_extract(data, '$.tokens.output'), json_extract(data, '$.tokens.reasoning'), \
             json_extract(data, '$.tokens.input'), json_extract(data, '$.tokens.cache.read'), \
             json_extract(data, '$.tokens.cache.write') \
             FROM session_message WHERE type = 'assistant' AND time_created >= ?1 \
             AND time_updated >= ?2 AND json_valid(data) ORDER BY time_updated",
        )?;
        let mut rows = statement.query((oldest_ms, self.read_until))?;
        while let Some(row) = rows.next()? {
            let (id, session): (String, String) = (row.get(0)?, row.get(1)?);
            self.read_until = row.get(3)?;
            let tokens = |column: usize| -> u64 {
                let count = row.get::<_, Option<i64>>(column).ok().flatten();
                count.map_or(0, |count| u64::try_from(count).unwrap_or(0))
            };
            let written = tokens(5).saturating_add(tokens(6));
            let read = tokens(7)
                .saturating_add(tokens(8))
                .saturating_add(tokens(9));
            // Not finished yet, or failed.
            if written == 0 && read == 0 {
                continue;
            }
            let Ok(at) = Timestamp::from_millisecond(row.get(2)?) else {
                continue;
            };
            let model: Option<String> = row.get(4).unwrap_or_default();
            // Some providers put the maker first: `qwen/qwen3`.
            let model = model.as_deref().and_then(|model| model.rsplit('/').next());
            let reply = Reply {
                day: zone.to_datetime(at).date(),
                tool: Tool::Opencode,
                session: hash(session),
                model: model_id(model.unwrap_or_default()),
                written,
                read,
            };
            add(hash((Tool::Opencode, id)), reply);
        }
        Ok(())
    }
}

impl Source for OpencodeDatabase {
    fn read(&mut self, oldest: SystemTime, zone: &TimeZone, add: &mut dyn FnMut(u64, Reply)) {
        if !self.path.is_file() {
            return;
        }
        let oldest = oldest.duration_since(UNIX_EPOCH).unwrap_or_default();
        let oldest_ms = i64::try_from(oldest.as_millis()).unwrap_or(i64::MAX);
        if let Err(error) = self.read_new(oldest_ms, zone, add) {
            // Busy, or a version of OpenCode with other tables.
            tracing::debug!(module = "ai_activity", "OpenCode's database: {error}");
        }
    }
}

/// Collects what was added to the sessions since the last scan.
struct Scanner {
    sources: Vec<Box<dyn Source>>,
    /// By message, as a resumed session repeats its history in a new file.
    replies: HashMap<u64, Reply>,
}

fn hash(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

impl Scanner {
    fn new(config: &AiActivityConfig) -> Self {
        let mut sources: Vec<Box<dyn Source>> = Vec::new();
        for (tool, dir) in [
            (Tool::Claude, &config.claude_dir),
            (Tool::Codex, &config.codex_dir),
        ] {
            if let Some(dir) = dir {
                sources.push(Box::new(Transcripts::new(tool, dir.clone())));
            }
        }
        if let Some(dir) = &config.opencode_dir {
            sources.push(Box::new(OpencodeDatabase {
                path: opencode::database(dir),
                read_until: 0,
            }));
        }
        Self {
            sources,
            replies: HashMap::new(),
        }
    }

    /// The value to publish, or None when nothing was used in the published days.
    fn scan(&mut self, now: Timestamp, zone: &TimeZone) -> Option<Value> {
        let today = zone.to_datetime(now).date();
        let first = today
            .checked_sub(i64::try_from(DAYS - 1).ok()?.days())
            .ok()?;
        self.replies.retain(|_, reply| reply.day >= first);
        let oldest = UNIX_EPOCH
            .checked_add(Duration::from_secs(u64::try_from(now.as_second()).ok()?))?
            .checked_sub(MAX_FILE_AGE)?;
        let replies = &mut self.replies;
        for source in &mut self.sources {
            source.read(oldest, zone, &mut |key, reply| {
                if reply.day < first || reply.day > today || replies.len() >= MAX_REPLIES {
                    return;
                }
                // A message is written more than once; the last time has the total.
                replies
                    .entry(key)
                    .and_modify(|known| {
                        known.written = known.written.max(reply.written);
                        known.read = known.read.max(reply.read);
                    })
                    .or_insert(reply);
            });
        }
        summary(self.replies.values(), today)
    }
}

/// Transcripts below `root` written since `oldest`, at most [`MAX_FILES`] of the newest.
fn transcripts(root: &Path, oldest: SystemTime) -> Vec<PathBuf> {
    let mut found: Vec<(SystemTime, PathBuf)> = Vec::new();
    let mut folders = vec![(root.to_path_buf(), 0)];
    while let Some((folder, depth)) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            // Links are not followed.
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() && depth < MAX_DEPTH {
                folders.push((path, depth + 1));
            } else if kind.is_file()
                && path.extension().is_some_and(|extension| extension == "jsonl")
                // Not the folder entry's copy: on Windows that lags behind.
                && let Ok(modified) = std::fs::metadata(&path).and_then(|data| data.modified())
                && modified >= oldest
            {
                found.push((modified, path));
            }
        }
    }
    found.sort_unstable_by(|a, b| b.cmp(a));
    found.truncate(MAX_FILES);
    // Oldest first, so the first copy of a repeated reply is the original.
    found.into_iter().rev().map(|(_, path)| path).collect()
}

/// Calls `visit` with every complete line after `progress`. A line still being written is left
/// for the next time.
fn read_new_lines(
    path: &Path,
    progress: &mut Progress,
    mut visit: impl FnMut(&str, &mut Progress),
) -> std::io::Result<()> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    if len < progress.offset {
        *progress = Progress::default();
    }
    if len == progress.offset {
        return Ok(());
    }
    file.seek(SeekFrom::Start(progress.offset))?;
    let mut reader = BufReader::with_capacity(256 * 1024, file);
    let mut line = Vec::new();
    loop {
        line.clear();
        let size = reader.read_until(b'\n', &mut line)?;
        if line.last() != Some(&b'\n') {
            return Ok(());
        }
        progress.offset += size as u64;
        if let Ok(text) = std::str::from_utf8(&line) {
            visit(text, progress);
        }
    }
}

/// A model id fit to publish, or an empty string.
fn model_id(text: &str) -> String {
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_');
    if text.len() <= 64 && text.chars().all(allowed) {
        text.to_owned()
    } else {
        String::new()
    }
}

fn local_day(timestamp: &str, zone: &TimeZone) -> Option<Date> {
    let at: Timestamp = timestamp.parse().ok()?;
    Some(zone.to_datetime(at).date())
}

#[derive(Deserialize)]
struct ClaudeLine {
    #[serde(rename = "type")]
    kind: String,
    timestamp: String,
    #[serde(rename = "sessionId", default)]
    session: String,
    message: ClaudeMessage,
}

#[derive(Deserialize)]
struct ClaudeMessage {
    id: String,
    #[serde(default)]
    model: String,
    usage: ClaudeUsage,
}

#[derive(Deserialize)]
struct ClaudeUsage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    cache_creation_input_tokens: u64,
    #[serde(default)]
    cache_read_input_tokens: u64,
}

/// The reply on one line of a Claude Code transcript.
fn claude_reply(line: &str, zone: &TimeZone) -> Option<(u64, Reply)> {
    if !line.contains("\"usage\"") {
        return None;
    }
    let line: ClaudeLine = serde_json::from_str(line).ok()?;
    // `<synthetic>` marks messages Claude Code wrote itself, such as errors.
    if line.kind != "assistant" || line.message.model.starts_with('<') {
        return None;
    }
    let usage = &line.message.usage;
    let reply = Reply {
        day: local_day(&line.timestamp, zone)?,
        tool: Tool::Claude,
        session: hash(&line.session),
        model: model_id(&line.message.model),
        written: usage.output_tokens,
        read: usage
            .input_tokens
            .saturating_add(usage.cache_creation_input_tokens)
            .saturating_add(usage.cache_read_input_tokens),
    };
    Some((hash((Tool::Claude, &line.message.id)), reply))
}

/// The reply on one line of a Codex transcript.
fn codex_reply(
    line: &str,
    progress: &mut Progress,
    session: u64,
    zone: &TimeZone,
) -> Option<(u64, Reply)> {
    if !line.contains("\"token_count\"") && !line.contains("\"turn_context\"") {
        return None;
    }
    let line: Value = serde_json::from_str(line).ok()?;
    let payload = &line["payload"];
    if line["type"] == "turn_context" {
        progress.model = model_id(payload["model"].as_str()?);
        return None;
    }
    if payload["type"] != "token_count" {
        return None;
    }
    let total = payload["info"]["total_token_usage"]["total_tokens"].as_u64()?;
    if total == progress.total {
        return None;
    }
    progress.total = total;
    let timestamp = line["timestamp"].as_str()?;
    let last = &payload["info"]["last_token_usage"];
    let reply = Reply {
        day: local_day(timestamp, zone)?,
        tool: Tool::Codex,
        session,
        model: progress.model.clone(),
        written: last["output_tokens"].as_u64()?,
        read: last["input_tokens"].as_u64()?,
    };
    Some((hash((Tool::Codex, timestamp, total)), reply))
}

#[derive(Clone, Debug, Default)]
struct DayCount {
    written: u64,
    read: u64,
    replies: u64,
    sessions: HashSet<u64>,
}

fn summary<'a>(replies: impl Iterator<Item = &'a Reply>, today: Date) -> Option<Value> {
    let mut tools: BTreeMap<Tool, Vec<DayCount>> = BTreeMap::new();
    let mut models: BTreeMap<&str, u64> = BTreeMap::new();
    for reply in replies {
        let Some(index) = usize::try_from((today - reply.day).get_days())
            .ok()
            .and_then(|age| (DAYS - 1).checked_sub(age))
        else {
            continue;
        };
        let days = tools
            .entry(reply.tool)
            .or_insert_with(|| vec![DayCount::default(); DAYS]);
        if let Some(day) = days.get_mut(index) {
            day.written = day.written.saturating_add(reply.written);
            day.read = day.read.saturating_add(reply.read);
            day.replies += 1;
            day.sessions.insert(reply.session);
        }
        if !reply.model.is_empty() {
            let written = models.entry(&reply.model).or_default();
            *written = written.saturating_add(reply.written);
        }
    }
    if tools.is_empty() {
        return None;
    }
    let tools: Vec<Value> = tools
        .into_iter()
        .map(|(tool, days)| {
            let days: Vec<Value> = days
                .iter()
                .map(|day| json!([day.written, day.read, day.replies, day.sessions.len()]))
                .collect();
            json!({ "id": tool.id(), "days": days })
        })
        .collect();
    let mut models: Vec<(&str, u64)> = models.into_iter().collect();
    models.sort_by_key(|(_, written)| std::cmp::Reverse(*written));
    let models: Vec<Value> = models
        .into_iter()
        .filter(|(_, written)| *written > 0)
        .take(MAX_MODELS)
        .map(|(id, written)| json!({ "id": id, "written": written }))
        .collect();
    Some(json!({ "day": today.to_string(), "tools": tools, "models": models }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::io::Write;

    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let mut bytes = [0u8; 8];
            getrandom::fill(&mut bytes).unwrap();
            let dir = std::env::temp_dir().join(format!("glance-activity-{}", hash(bytes)));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn append(&self, name: &str, text: &str) {
            let path = self.0.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let mut options = std::fs::OpenOptions::new();
            let mut file = options.create(true).append(true).open(path).unwrap();
            file.write_all(text.as_bytes()).unwrap();
        }

        fn scanner(&self) -> Scanner {
            Scanner::new(&AiActivityConfig {
                claude_dir: Some(self.0.join("claude")),
                codex_dir: Some(self.0.join("codex")),
                opencode_dir: Some(self.0.join("opencode")),
            })
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Files written now must count as recent, so the tests run at the real time.
    fn today_at(hour: i8) -> Timestamp {
        let day = TimeZone::UTC.to_datetime(Timestamp::now()).date();
        TimeZone::UTC.to_timestamp(day.at(hour, 0, 0, 0)).unwrap()
    }

    fn claude(id: &str, session: &str, at: Timestamp, model: &str, written: u64) -> String {
        json!({
            "type": "assistant", "timestamp": at.to_string(), "sessionId": session,
            "cwd": "/home/me/secret-project",
            "message": {
                "id": id, "model": model, "content": [{"type": "text", "text": "SECRET TEXT"}],
                "usage": {
                    "input_tokens": 1, "output_tokens": written,
                    "cache_creation_input_tokens": 10, "cache_read_input_tokens": 100,
                },
            },
        })
        .to_string()
            + "\n"
    }

    #[test]
    fn claude_replies_are_counted_once_and_only_counts_leave() {
        let dir = TempDir::new();
        let now = today_at(12);
        let yesterday = now - 24.hours();
        // Two lines of one message, then a resumed session that repeats it in another file.
        let first = claude("m1", "s1", now, "claude-opus-5-6", 5);
        let last = claude("m1", "s1", now, "claude-opus-5-6", 40);
        dir.append("claude/project/a.jsonl", &(first + &last));
        dir.append("claude/project/b.jsonl", &last);
        dir.append(
            "claude/project/s1/subagents/c.jsonl",
            &(claude("m2", "s1", now, "claude-haiku-5-5", 2)
                + &claude("m3", "s2", yesterday, "claude-haiku-5-5", 7)
                + &claude("m4", "s2", now - 240.hours(), "claude-haiku-5-5", 999)
                + &claude("m5", "s2", now, "<synthetic>", 999)
                + "{\"usage\": broken\n"),
        );
        let value = dir.scanner().scan(now, &TimeZone::UTC).unwrap();
        assert_eq!(value["tools"].as_array().unwrap().len(), 1);
        assert_eq!(value["tools"][0]["id"], "claude");
        let days = value["tools"][0]["days"].as_array().unwrap();
        assert_eq!(days.len(), DAYS);
        assert_eq!(days[6], json!([42, 222, 2, 1]));
        assert_eq!(days[5], json!([7, 111, 1, 1]));
        assert_eq!(days[0], json!([0, 0, 0, 0]));
        assert_eq!(
            value["models"],
            json!([
                {"id": "claude-opus-5-6", "written": 40},
                {"id": "claude-haiku-5-5", "written": 9},
            ])
        );
        let text = value.to_string();
        assert!(!text.contains("SECRET") && !text.contains("project"));
    }

    #[test]
    fn new_lines_are_added_and_a_half_written_line_waits() {
        let dir = TempDir::new();
        let now = today_at(12);
        let mut scanner = dir.scanner();
        assert!(scanner.scan(now, &TimeZone::UTC).is_none());
        dir.append("claude/a.jsonl", &claude("m1", "s", now, "x", 1));
        let written = |value: Option<Value>| value.unwrap()["tools"][0]["days"][6][0].clone();
        assert_eq!(written(scanner.scan(now, &TimeZone::UTC)), 1);
        let line = claude("m2", "s", now, "x", 2);
        let (head, tail) = line.split_at(40);
        dir.append("claude/a.jsonl", head);
        assert_eq!(written(scanner.scan(now, &TimeZone::UTC)), 1);
        dir.append("claude/a.jsonl", tail);
        assert_eq!(written(scanner.scan(now, &TimeZone::UTC)), 3);
        assert_eq!(written(scanner.scan(now, &TimeZone::UTC)), 3);
        // A replaced file is read again without counting anything twice.
        std::fs::write(dir.0.join("claude/a.jsonl"), claude("m2", "s", now, "x", 2)).unwrap();
        assert_eq!(written(scanner.scan(now, &TimeZone::UTC)), 3);
    }

    #[test]
    fn codex_counts_use_the_last_figures_and_skip_repeats() {
        let dir = TempDir::new();
        let now = today_at(12);
        let count = |total: u64, read: u64, written: u64| {
            json!({
                "timestamp": now.to_string(), "type": "event_msg",
                "payload": {"type": "token_count", "info": {
                    "total_token_usage": {"total_tokens": total},
                    "last_token_usage": {"input_tokens": read, "output_tokens": written},
                }},
            })
            .to_string()
                + "\n"
        };
        let context = json!({"type": "turn_context", "payload": {"model": "gpt-5.6-sol"}});
        let empty = json!({
            "timestamp": now.to_string(), "type": "event_msg",
            "payload": {"type": "token_count", "info": null},
        });
        dir.append(
            "codex/2026/12/29/rollout-a.jsonl",
            &format!(
                "{context}\n{empty}\n{}{}{}",
                count(50, 40, 10),
                count(50, 40, 10),
                count(90, 30, 10)
            ),
        );
        let value = dir.scanner().scan(now, &TimeZone::UTC).unwrap();
        assert_eq!(value["tools"][0]["id"], "codex");
        assert_eq!(value["tools"][0]["days"][6], json!([20, 70, 2, 1]));
        assert_eq!(value["models"][0]["id"], "gpt-5.6-sol");
    }

    #[test]
    fn opencode_answers_are_read_from_its_database_as_they_change() {
        let dir = TempDir::new();
        let now = today_at(12);
        let mut scanner = dir.scanner();
        assert!(scanner.scan(now, &TimeZone::UTC).is_none());
        std::fs::create_dir_all(dir.0.join("opencode")).unwrap();
        let database = rusqlite::Connection::open(dir.0.join("opencode/opencode.db")).unwrap();
        database
            .execute_batch(
                "PRAGMA journal_mode = WAL; CREATE TABLE session_message (id TEXT PRIMARY KEY, \
                 session_id TEXT, type TEXT, time_created INTEGER, time_updated INTEGER, data TEXT)",
            )
            .unwrap();
        let add = |id: &str, kind: &str, at: Timestamp, updated: i64, data: &str| {
            let at = at.as_millisecond();
            database
                .execute(
                    "INSERT OR REPLACE INTO session_message VALUES (?1, 's', ?2, ?3, ?4, ?5)",
                    (id, kind, at, at + updated, data),
                )
                .unwrap();
        };
        let answer = |written: u64| {
            json!({
                "model": {"id": "maker/model-1", "providerID": "x"},
                "content": [{"type": "text", "text": "SECRET TEXT"}],
                "tokens": {"input": 1, "output": written, "reasoning": 5,
                    "cache": {"read": 100, "write": 10}},
            })
            .to_string()
        };
        add("m1", "assistant", now, 0, &answer(10));
        add("m2", "user", now, 1, &answer(999));
        add("m3", "assistant", now, 2, "{broken");
        add("m4", "assistant", now, 3, "{}");
        add("m5", "assistant", now - 240.hours(), 0, &answer(999));
        let value = scanner.scan(now, &TimeZone::UTC).unwrap();
        assert_eq!(value["tools"][0]["id"], "opencode");
        assert_eq!(value["tools"][0]["days"][6], json!([15, 111, 1, 1]));
        assert_eq!(value["models"], json!([{"id": "model-1", "written": 15}]));
        assert!(!value.to_string().contains("SECRET"));
        // An answer that was still being written, and a finished one that grew.
        add("m4", "assistant", now, 50, &answer(1));
        add("m1", "assistant", now, 60, &answer(20));
        let value = scanner.scan(now, &TimeZone::UTC).unwrap();
        assert_eq!(value["tools"][0]["days"][6], json!([31, 222, 2, 1]));
    }

    #[test]
    fn days_follow_the_local_time_zone() {
        let dir = TempDir::new();
        let now = today_at(20);
        let zone = TimeZone::fixed(jiff::tz::Offset::from_seconds(20_700).unwrap());
        // 17:00 UTC is still the day before 20:00 UTC in Kathmandu (+05:45).
        dir.append(
            "claude/a.jsonl",
            &(claude("m1", "s", now, "x", 1) + &claude("m2", "s", now - 3.hours(), "x", 2)),
        );
        let value = dir.scanner().scan(now, &zone).unwrap();
        assert_eq!(value["tools"][0]["days"][6][0], 1);
        assert_eq!(value["tools"][0]["days"][5][0], 2);
        assert_eq!(value["day"], zone.to_datetime(now).date().to_string());
    }

    #[test]
    fn odd_model_ids_are_not_published() {
        assert_eq!(model_id("claude-opus-5-6"), "claude-opus-5-6");
        assert_eq!(model_id("two words"), "");
        assert_eq!(model_id(&"x".repeat(65)), "");
    }

    /// Prints this computer's own figures: `cargo test … real_transcripts -- --ignored --nocapture`.
    #[test]
    #[ignore = "reads this computer's transcripts"]
    fn real_transcripts() {
        let module = AiActivityModule::new(AiActivityConfig::default()).unwrap();
        let mut scanner = Scanner::new(&module.config);
        for _ in 0..2 {
            let start = std::time::Instant::now();
            let value = scanner.scan(Timestamp::now(), &TimeZone::system());
            println!("{:?} {}", start.elapsed(), value.unwrap_or_default());
        }
    }
}
