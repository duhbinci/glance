//! Claude usage module, shared by every OS.
//!
//! WP-B3 reads the Claude status-line tap file and publishes topic `ai.claude`:
//! `{"label":"server","at":0,"fiveHour":{"pct":23.5,"resetsAt":0},
//! "weekly":{"pct":40,"resetsAt":0}}`. The tap file is written by
//! `scripts/claude-usage-tap.sh` / `.ps1` from Claude Code's status line. Only
//! the plan percentages and reset times are kept: no Claude token, credential
//! or settings file is read.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use glance_protocol::{Ident, Module as ModuleInfo, Topic};
use serde_json::{Value, json};

use crate::module::{ActionPermission, BoxFuture, Module, ModuleContext};

const CLAUDE_USAGE_TOPIC: &str = "ai.claude";
/// The tap file is re-read at this interval while a phone subscribes.
const READ_INTERVAL: Duration = Duration::from_secs(30);
/// How long the phone keeps the last published value.
const CLAUDE_USAGE_TTL: Duration = Duration::from_secs(600);
/// A document whose `at` is older than this says nothing about now.
const MAX_AGE_MS: u64 = 7 * 86_400_000;
/// A reset further away than this (the weekly window is 7 days) is not believable.
const MAX_AHEAD_MS: u64 = 8 * 86_400_000;
/// Clock skew tolerated between the computer that wrote the file and this one.
const CLOCK_SLACK_MS: u64 = 60_000;

/// Configuration for the Claude usage module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaudeUsageConfig {
    /// Tap file path; `None` uses `CLAUDE_USAGE_FILE` or the platform default.
    pub tap_file: Option<PathBuf>,
    /// Label shown on the phone with the figures.
    pub label: String,
}

impl Default for ClaudeUsageConfig {
    fn default() -> Self {
        Self {
            tap_file: None,
            label: "Claude".to_string(),
        }
    }
}

/// Claude usage module.
pub struct ClaudeUsageModule {
    config: ClaudeUsageConfig,
    path: Option<PathBuf>,
    info: ModuleInfo,
    topic: Topic,
}

/// `CLAUDE_USAGE_FILE`, else `%LOCALAPPDATA%\Glance\claude-usage.json` on Windows and
/// `~/.local/state/glance/claude-usage.json` elsewhere.
fn default_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("CLAUDE_USAGE_FILE").filter(|path| !path.is_empty()) {
        return Some(path.into());
    }
    if cfg!(windows) {
        let base = std::env::var_os("LOCALAPPDATA")?;
        Some(PathBuf::from(base).join("Glance").join("claude-usage.json"))
    } else {
        let home = std::env::var_os("HOME")?;
        Some(PathBuf::from(home).join(".local/state/glance/claude-usage.json"))
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}

impl ClaudeUsageModule {
    /// Creates the module with the default path and label.
    pub fn new() -> Result<Self, &'static str> {
        Self::with_config(ClaudeUsageConfig::default())
    }

    /// Creates the module from config.
    pub fn with_config(config: ClaudeUsageConfig) -> Result<Self, &'static str> {
        let id = Ident::parse("claude_usage").map_err(|_| "invalid claude_usage module id")?;
        let topic = Topic::parse(CLAUDE_USAGE_TOPIC).map_err(|_| "invalid ai.claude topic")?;
        let info = ModuleInfo {
            id,
            topics: vec![topic.clone()],
            actions: Vec::new(),
        };
        let path = config.tap_file.clone().or_else(default_path);
        Ok(Self {
            config,
            path,
            info,
            topic,
        })
    }

    /// Returns the configured label.
    pub fn label(&self) -> &str {
        &self.config.label
    }

    /// Returns the resolved tap file path, if there is one.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }
}

impl Module for ClaudeUsageModule {
    fn info(&self) -> ModuleInfo {
        self.info.clone()
    }

    fn action_permission(&self) -> ActionPermission {
        ActionPermission::Actions
    }

    fn run(&self, ctx: ModuleContext) -> BoxFuture<'_, ()> {
        let topic = self.topic.clone();
        let path = self.path.clone();
        let label = self.config.label.clone();
        Box::pin(async move {
            loop {
                ctx.wanted(&topic).await;
                let mut tracker = ChangeTracker::default();
                while ctx.is_wanted(&topic) {
                    let value = path
                        .as_deref()
                        .and_then(|path| read_file(path, now_ms()))
                        .map(|windows| labeled(windows, &label));
                    if let Some(value) = tracker.update(value) {
                        ctx.publish(&topic, value, CLAUDE_USAGE_TTL);
                    }
                    tokio::time::sleep(READ_INTERVAL).await;
                }
            }
        })
    }
}

/// Remembers the last published value so an unchanged reading is not sent again.
#[derive(Default)]
struct ChangeTracker {
    last: Option<Value>,
}

impl ChangeTracker {
    /// The value to publish now, or None when it is missing or unchanged. A bad
    /// or missing reading forgets the last value, so the same data is published
    /// again after the file comes back.
    fn update(&mut self, value: Option<Value>) -> Option<Value> {
        match value {
            None => {
                self.last = None;
                None
            }
            Some(value) if self.last.as_ref() == Some(&value) => None,
            Some(value) => {
                self.last = Some(value.clone());
                Some(value)
            }
        }
    }
}

/// A window with a percent in 0..=100 and a believable reset time; anything
/// else is null. A reset that already passed is kept: the phone shows it as
/// reset.
fn window(value: &Value, now_ms: u64) -> Value {
    let pct = value["pct"]
        .as_f64()
        .filter(|pct| (0.0..=100.0).contains(pct));
    let resets = value["resetsAt"]
        .as_u64()
        .filter(|at| *at > 0 && *at <= now_ms.saturating_add(MAX_AHEAD_MS));
    match (pct, resets) {
        (Some(pct), Some(resets)) => json!({
            "pct": (pct * 10.0).round() / 10.0,
            "resetsAt": resets,
        }),
        _ => Value::Null,
    }
}

/// Only the known fields of a tap document, validated. None when `at` is
/// missing, more than a minute ahead of now or 7 days old, or neither window is
/// usable. A little clock skew is tolerated (`at` is then now).
fn sanitize(value: &Value, now_ms: u64) -> Option<Value> {
    let at = value["at"].as_u64()?;
    if at > now_ms.saturating_add(CLOCK_SLACK_MS) || now_ms.saturating_sub(at) >= MAX_AGE_MS {
        return None;
    }
    let five = window(&value["fiveHour"], now_ms);
    let weekly = window(&value["sevenDay"], now_ms);
    if five.is_null() && weekly.is_null() {
        return None;
    }
    Some(json!({
        "at": at.min(now_ms),
        "fiveHour": five,
        "weekly": weekly,
    }))
}

/// Validates one tap document; the tap uses `sevenDay`, the topic `weekly`.
fn parse(text: &str, now_ms: u64) -> Option<Value> {
    sanitize(&serde_json::from_str(text).ok()?, now_ms)
}

/// Validated tap document from `path`; a missing or unreadable file is no data.
fn read_file(path: &Path, now_ms: u64) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    parse(&text, now_ms)
}

/// Adds the configured label to a validated tap document.
fn labeled(mut windows: Value, label: &str) -> Value {
    if let Some(map) = windows.as_object_mut() {
        map.insert("label".to_string(), json!(label));
    }
    windows
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000_000;

    fn usage(pct: f64, at: u64) -> Value {
        json!({
            "fiveHour": { "pct": pct, "resetsAt": NOW + 3_600_000 },
            "sevenDay": null,
            "at": at,
        })
    }

    fn temp_file() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        std::env::temp_dir().join(format!(
            "glance-claude-usage-{}-{nanos}.json",
            std::process::id()
        ))
    }

    #[test]
    fn module_metadata_and_config() {
        let module = ClaudeUsageModule::new().unwrap();
        let info = module.info();
        assert_eq!(info.id.as_str(), "claude_usage");
        assert_eq!(info.topics.len(), 1);
        assert_eq!(info.topics[0].as_str(), "ai.claude");
        assert!(info.actions.is_empty());

        let configured = ClaudeUsageModule::with_config(ClaudeUsageConfig {
            tap_file: Some(PathBuf::from("tap.json")),
            label: "work".to_string(),
        })
        .unwrap();
        assert_eq!(configured.label(), "work");
        assert_eq!(configured.path(), Some(Path::new("tap.json")));
    }

    #[test]
    fn only_known_valid_fields_survive() {
        let raw = json!({
            "fiveHour": { "pct": 23.46, "resetsAt": NOW + 1000, "token": "x" },
            "sevenDay": { "pct": 120, "resetsAt": NOW + 1000 },
            "at": NOW - 5000, "secret": "y",
        });
        assert_eq!(
            sanitize(&raw, NOW).unwrap(),
            json!({
                "at": NOW - 5000,
                "fiveHour": { "pct": 23.5, "resetsAt": NOW + 1000 },
                "weekly": null,
            })
        );
        for bad in [
            json!({ "fiveHour": { "pct": -1, "resetsAt": NOW }, "at": NOW }),
            json!({ "fiveHour": { "pct": 5, "resetsAt": 0 }, "at": NOW }),
            json!({ "fiveHour": { "pct": 5, "resetsAt": NOW + 9 * 86_400_000 }, "at": NOW }),
            json!({ "fiveHour": { "pct": "5", "resetsAt": NOW }, "at": NOW }),
            json!({ "fiveHour": { "pct": 5, "resetsAt": NOW } }),
            json!("text"),
            Value::Null,
        ] {
            assert!(sanitize(&bad, NOW).is_none(), "{bad}");
        }
    }

    #[test]
    fn at_is_never_in_the_future_or_ancient() {
        assert_eq!(sanitize(&usage(5.0, NOW + 30_000), NOW).unwrap()["at"], NOW);
        assert!(sanitize(&usage(5.0, NOW + 61_000), NOW).is_none());
        assert!(sanitize(&usage(5.0, NOW - 6 * 86_400_000), NOW).is_some());
        assert!(sanitize(&usage(5.0, NOW - 7 * 86_400_000), NOW).is_none());
    }

    #[test]
    fn keeps_only_the_known_fields() {
        let text = r#"{"fiveHour":{"pct":23.5,"resetsAt":1800000600000,"extra":1},"sevenDay":null,
                       "at":1799999990000,"token":"secret","cwd":"/x"}"#;
        assert_eq!(
            parse(text, NOW).unwrap(),
            json!({
                "at": 1_799_999_990_000_u64,
                "fiveHour": {"pct": 23.5, "resetsAt": 1_800_000_600_000_u64},
                "weekly": null,
            })
        );
    }

    #[test]
    fn a_bad_window_becomes_null_and_no_window_means_nothing() {
        let bad = |five: &str| {
            parse(
                &format!(r#"{{"fiveHour":{five},"sevenDay":{{"pct":10,"resetsAt":1800100000000}},"at":{NOW}}}"#),
                NOW,
            )
            .unwrap()
        };
        assert!(bad(r#"{"pct":101,"resetsAt":1800000600000}"#)["fiveHour"].is_null());
        assert!(bad(r#"{"pct":-1,"resetsAt":1800000600000}"#)["fiveHour"].is_null());
        assert!(bad(r#"{"pct":"7","resetsAt":1800000600000}"#)["fiveHour"].is_null());
        assert!(bad(r#"{"pct":7}"#)["fiveHour"].is_null());
        assert!(bad(r#"{"pct":7,"resetsAt":0}"#)["fiveHour"].is_null());
        assert!(bad(r#"{"pct":7,"resetsAt":9999999999999}"#)["fiveHour"].is_null());
        assert_eq!(bad("null")["weekly"]["pct"], 10.0);
        assert!(
            parse(
                &format!(r#"{{"fiveHour":null,"sevenDay":null,"at":{NOW}}}"#),
                NOW
            )
            .is_none()
        );
    }

    #[test]
    fn at_must_be_recent_and_not_from_the_future() {
        let window = r#""fiveHour":{"pct":1,"resetsAt":1800000600000}"#;
        let file = |at: u64| format!("{{{window},\"at\":{at}}}");
        assert!(parse(&file(NOW - 6 * 86_400_000), NOW).is_some());
        assert!(parse(&file(NOW - 7 * 86_400_000), NOW).is_none());
        assert!(parse(&file(NOW + 30_000), NOW).is_some());
        assert!(parse(&file(NOW + 120_000), NOW).is_none());
        assert!(parse(&format!("{{{window}}}"), NOW).is_none(), "no at");
        assert!(parse("not json", NOW).is_none());
        assert!(parse("[]", NOW).is_none());
    }

    #[test]
    fn the_file_is_read_and_a_missing_one_is_no_data() {
        let path = temp_file();
        std::fs::write(&path, usage(40.0, NOW - 1000).to_string()).unwrap();
        assert_eq!(read_file(&path, NOW).unwrap()["fiveHour"]["pct"], 40.0);
        std::fs::write(&path, "{ not json").unwrap();
        assert!(read_file(&path, NOW).is_none());
        std::fs::remove_file(&path).unwrap();
        assert!(read_file(&path, NOW).is_none());
    }

    #[test]
    fn only_changed_values_are_published() {
        let mut tracker = ChangeTracker::default();
        let value = json!({
            "label": "server", "at": NOW,
            "fiveHour": { "pct": 10.0, "resetsAt": NOW + 1000 }, "weekly": null,
        });
        assert!(tracker.update(None).is_none());
        assert_eq!(tracker.update(Some(value.clone())).unwrap(), value);
        assert!(tracker.update(Some(value.clone())).is_none(), "unchanged");
        let mut changed = value;
        changed["fiveHour"]["pct"] = json!(20.0);
        assert_eq!(tracker.update(Some(changed.clone())).unwrap(), changed);
        assert!(
            tracker.update(None).is_none(),
            "missing file publishes nothing"
        );
        assert_eq!(
            tracker.update(Some(changed.clone())).unwrap(),
            changed,
            "the same data is published again after a gap"
        );
    }

    #[test]
    fn a_past_reset_is_kept_but_a_zero_or_far_one_is_not() {
        let five = |resets: u64| json!({ "fiveHour": { "pct": 5, "resetsAt": resets }, "at": NOW });
        assert!(sanitize(&five(1), NOW).is_some());
        assert!(sanitize(&five(0), NOW).is_none());
        assert!(sanitize(&five(NOW + MAX_AHEAD_MS), NOW).is_some());
        assert!(sanitize(&five(NOW + MAX_AHEAD_MS + 1), NOW).is_none());
    }

    #[test]
    fn labels_only_apply_to_objects() {
        assert_eq!(labeled(json!("text"), "work"), json!("text"));
        assert_eq!(
            labeled(json!({"at": 1}), "work"),
            json!({"at": 1, "label": "work"})
        );
    }

    #[test]
    fn a_directory_is_not_a_readable_tap_file() {
        assert!(read_file(&std::env::temp_dir(), NOW).is_none());
    }

    #[tokio::test]
    async fn run_publishes_a_labeled_reading_when_subscribed() {
        let path = temp_file();
        let at = now_ms().saturating_sub(1000);
        let document = json!({
            "fiveHour": { "pct": 42.0, "resetsAt": at + 3_600_000 },
            "at": at,
        });
        std::fs::write(&path, document.to_string()).unwrap();
        let module = ClaudeUsageModule::with_config(ClaudeUsageConfig {
            tap_file: Some(path.clone()),
            label: "work".to_string(),
        })
        .unwrap();
        let (hub, mut runtimes) = crate::module::Hub::new(vec![Box::new(module)]).unwrap();
        let topic = Topic::parse("ai.claude").unwrap();
        let (id, _) = hub.register_subscriber(std::slice::from_ref(&topic));
        let (module, ctx) = runtimes.pop().unwrap();
        let task = tokio::spawn(async move { module.run(ctx).await });

        let mut sent = std::collections::HashMap::new();
        let mut updates = Vec::new();
        for _ in 0..100 {
            updates = hub.pending_updates(
                std::slice::from_ref(&topic),
                &mut sent,
                true,
                tokio::time::Instant::now(),
            );
            if !updates.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].value["label"], "work");
        assert_eq!(updates[0].value["fiveHour"]["pct"], 42.0);
        task.abort();
        hub.remove_subscriber(id);
        let _ = std::fs::remove_file(&path);
    }
}
