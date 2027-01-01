//! OpenCode: its plan usage, and where its data is for the activity module.
//!
//! Publishes topic `ai.opencode`:
//! `{"label":"OpenCode Go","at":0,"meters":[{"minutes":300,"pct":23.5,"resetsAt":0,"limited":false}]}`.
//!
//! OpenCode keeps no plan figures on disk, so they are asked from opencode.ai with the login
//! OpenCode itself saved in its database, or else the key in `OPENCODE_API_KEY`. The login is
//! read before each request and not kept, sent only to opencode.ai, never logged, and never
//! renewed here: that would sign OpenCode out. The database is only ever opened for reading.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use glance_protocol::{Ident, Module as ModuleInfo, Topic};
use rusqlite::{Connection, OpenFlags};
use serde::Deserialize;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use super::github::parse_timestamp_ms;
use super::http;
use crate::module::{ActionPermission, BoxFuture, Module, ModuleContext};

const OPENCODE_USAGE_TOPIC: &str = "ai.opencode";
const USAGE_URL: &str = "https://opencode.ai/inference/go/v1/usage";
/// Logins for any other server (a company's own console) are not for [`USAGE_URL`].
const LOGIN_SERVER: &str = "https://opencode.ai/";
/// Gap between two requests while a phone subscribes.
const POLL_INTERVAL: Duration = Duration::from_secs(120);
/// Gap after a failure.
const RETRY_INTERVAL: Duration = Duration::from_secs(300);
/// How long the phone keeps the last published value.
const USAGE_TTL: Duration = Duration::from_secs(600);
/// How long to wait while OpenCode writes to its database.
const BUSY_TIMEOUT: Duration = Duration::from_secs(1);
/// The windows of the usage answer and their length in minutes.
const WINDOWS: [(&str, u64); 3] = [("rolling", 300), ("weekly", 10_080), ("monthly", 43_200)];

/// Configuration for the OpenCode usage module.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpencodeUsageConfig {
    /// OpenCode's data folder; `None` uses [`default_data_dir`].
    pub data_dir: Option<PathBuf>,
}

/// `$XDG_DATA_HOME/opencode`, else `.local/share/opencode` in the user's home, on every OS.
pub(super) fn default_data_dir() -> Option<PathBuf> {
    let set = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    let base = match set("XDG_DATA_HOME") {
        Some(base) => PathBuf::from(base),
        None => {
            let user = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
            PathBuf::from(set(user)?).join(".local/share")
        }
    };
    Some(base.join("opencode"))
}

/// The database in OpenCode's data folder.
pub(super) fn database(data_dir: &Path) -> PathBuf {
    data_dir.join("opencode.db")
}

/// Opens the database for reading; it is never created.
pub(super) fn open(path: &Path) -> rusqlite::Result<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let connection = Connection::open_with_flags(path, flags)?;
    connection.busy_timeout(BUSY_TIMEOUT)?;
    Ok(connection)
}

/// OpenCode plan usage module.
pub struct OpencodeUsageModule {
    dir: Option<PathBuf>,
    info: ModuleInfo,
    topic: Topic,
}

impl OpencodeUsageModule {
    /// Creates the module. OpenCode does not have to be installed yet.
    pub fn new(config: OpencodeUsageConfig) -> Result<Self, &'static str> {
        let id = Ident::parse("opencode_usage").map_err(|_| "invalid opencode_usage module id")?;
        let topic = Topic::parse(OPENCODE_USAGE_TOPIC).map_err(|_| "invalid ai.opencode topic")?;
        let info = ModuleInfo {
            id,
            topics: vec![topic.clone()],
            actions: Vec::new(),
        };
        Ok(Self {
            dir: config.data_dir.or_else(default_data_dir),
            info,
            topic,
        })
    }
}

impl Module for OpencodeUsageModule {
    fn info(&self) -> ModuleInfo {
        self.info.clone()
    }

    fn action_permission(&self) -> ActionPermission {
        ActionPermission::Actions
    }

    fn run(&self, ctx: ModuleContext) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            // The same failure is logged once.
            let mut logged = None;
            loop {
                ctx.wanted(&self.topic).await;
                while ctx.is_wanted(&self.topic) {
                    let delay = match fetch(self.dir.clone()).await {
                        Ok(value) => {
                            logged = None;
                            ctx.publish(&self.topic, value, USAGE_TTL);
                            POLL_INTERVAL
                        }
                        // The phone keeps what it has and shows its age.
                        Err(error) => {
                            if error != UsageError::NoLogin && logged != Some(error) {
                                tracing::warn!(module = "opencode_usage", "{error}");
                                logged = Some(error);
                            }
                            RETRY_INTERVAL
                        }
                    };
                    tokio::time::sleep(delay).await;
                }
            }
        })
    }
}

/// Why there are no figures. Never contains the login.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
enum UsageError {
    #[error("OpenCode has no current login")]
    NoLogin,
    #[error("OpenCode: {0}")]
    Http(http::HttpError),
    /// 401 and 403: signed out, or no Go subscription.
    #[error("OpenCode answered HTTP {0}")]
    Status(u16),
    #[error("OpenCode sent no usage figures")]
    Unreadable,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}

async fn fetch(dir: Option<PathBuf>) -> Result<Value, UsageError> {
    let login = tokio::task::spawn_blocking(move || {
        dir.and_then(|dir| saved_login(&database(&dir), now_ms()))
            .or_else(|| std::env::var("OPENCODE_API_KEY").ok().and_then(usable))
    })
    .await
    .ok()
    .flatten()
    .ok_or(UsageError::NoLogin)?;
    let authorization = Zeroizing::new(format!("Bearer {}", login.as_str()));
    let headers = [
        ("Accept", "application/json"),
        ("Authorization", authorization.as_str()),
    ];
    let reply = http::send("GET", USAGE_URL, &headers, None)
        .await
        .map_err(UsageError::Http)?;
    if reply.status != 200 {
        return Err(UsageError::Status(reply.status));
    }
    let body = serde_json::from_slice(&reply.body).map_err(|_| UsageError::Unreadable)?;
    usage_value(&body, now_ms()).ok_or(UsageError::Unreadable)
}

/// A key fit for a header.
fn usable(key: String) -> Option<Zeroizing<String>> {
    let key = Zeroizing::new(key);
    (!key.is_empty() && key.bytes().all(|byte| byte.is_ascii_graphic())).then_some(key)
}

#[derive(Deserialize)]
struct Login {
    access: String,
    /// Unix milliseconds.
    expires: u64,
    metadata: LoginMetadata,
}

#[derive(Deserialize)]
struct LoginMetadata {
    server: String,
}

/// The access token of the OpenCode account signed in to, unless it ran out. OpenCode renews it
/// the next time it is used.
fn saved_login(database: &Path, now_ms: u64) -> Option<Zeroizing<String>> {
    let text: String = open(database)
        .ok()?
        .query_row(
            "SELECT value FROM credential WHERE integration_id = 'opencode' AND active = 1 \
             ORDER BY time_updated DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .ok()?;
    let login: Login = serde_json::from_str(&Zeroizing::new(text)).ok()?;
    let access = usable(login.access)?;
    (login.expires > now_ms && login.metadata.server.starts_with(LOGIN_SERVER)).then_some(access)
}

/// The topic's value from the usage answer; `None` without any window.
fn usage_value(body: &Value, now_ms: u64) -> Option<Value> {
    let usage = body.get("usage").unwrap_or(body);
    let meters: Vec<Value> = WINDOWS
        .iter()
        .filter_map(|(key, minutes)| {
            let window = usage.get(*key)?;
            let pct = window["percent"].as_f64().filter(|pct| pct.is_finite())?;
            let resets_at = window["resetsAt"].as_str().and_then(parse_timestamp_ms);
            Some(json!({
                "minutes": minutes,
                "pct": (pct.clamp(0.0, 100.0) * 10.0).round() / 10.0,
                "resetsAt": resets_at,
                "limited": window["status"] == "rate-limited",
            }))
        })
        .collect();
    (!meters.is_empty()).then(|| json!({ "label": "OpenCode Go", "at": now_ms, "meters": meters }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    struct TempDb(PathBuf);

    impl TempDb {
        fn new() -> Self {
            let mut bytes = [0u8; 8];
            getrandom::fill(&mut bytes).unwrap();
            let name = format!("glance-opencode-{:x}", u64::from_le_bytes(bytes));
            let dir = std::env::temp_dir().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            Connection::open(database(&dir))
                .unwrap()
                .execute_batch(
                    "CREATE TABLE credential (id TEXT PRIMARY KEY, integration_id TEXT, \
                     value TEXT NOT NULL, active INTEGER, time_updated INTEGER NOT NULL)",
                )
                .unwrap();
            Self(dir)
        }

        fn add(&self, id: &str, integration: &str, active: bool, value: &str) {
            Connection::open(database(&self.0))
                .unwrap()
                .execute(
                    "INSERT INTO credential VALUES (?1, ?2, ?3, ?4, 1)",
                    (id, integration, value, active),
                )
                .unwrap();
        }

        fn login(&self, now_ms: u64) -> Option<String> {
            saved_login(&database(&self.0), now_ms).map(|login| login.to_string())
        }
    }

    impl Drop for TempDb {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn login(access: &str, server: &str) -> String {
        json!({
            "type": "oauth", "access": access, "refresh": "REFRESH", "expires": 1_000,
            "metadata": {"server": server, "email": "someone@example.com"},
        })
        .to_string()
    }

    #[test]
    fn the_active_login_is_used_until_it_runs_out() {
        let db = TempDb::new();
        assert_eq!(db.login(0), None);
        let console = "https://opencode.ai/console";
        db.add("a", "opencode", false, &login("old", console));
        db.add("b", "other", true, &login("not-ours", console));
        assert_eq!(db.login(0), None);
        db.add("c", "opencode", true, &login("token", console));
        assert_eq!(db.login(999).as_deref(), Some("token"));
        assert_eq!(db.login(1_000), None);
    }

    #[test]
    fn logins_of_other_servers_and_broken_ones_stay_here() {
        for server in [
            "https://opencode.ai.example.com/",
            "https://console.example/",
        ] {
            let db = TempDb::new();
            db.add("a", "opencode", true, &login("token", server));
            assert_eq!(db.login(0), None);
        }
        for value in ["not json", "{}", &login("bad\nheader", LOGIN_SERVER)] {
            let db = TempDb::new();
            db.add("a", "opencode", true, value);
            assert_eq!(db.login(0), None);
        }
        // Looking for a database that is not there does not make one.
        let missing = std::env::temp_dir().join("glance-no-opencode.db");
        assert!(saved_login(&missing, 0).is_none());
        assert!(!missing.exists());
    }

    #[test]
    fn usage_becomes_meters() {
        let body = json!({"usage": {
            "rolling": {"status": "ok", "percent": 12.34, "resetsAt": "1970-01-01T00:00:01.000Z"},
            "weekly": {"status": "ok"},
            "monthly": {"status": "rate-limited", "percent": 250, "resetsAt": "soon"},
        }});
        assert_eq!(
            usage_value(&body, 7).unwrap(),
            json!({"label": "OpenCode Go", "at": 7, "meters": [
                {"minutes": 300, "pct": 12.3, "resetsAt": 1_000, "limited": false},
                {"minutes": 43_200, "pct": 100.0, "resetsAt": null, "limited": true},
            ]})
        );
        assert!(usage_value(&json!({"usage": {}}), 7).is_none());
        assert!(usage_value(&json!([]), 7).is_none());
    }

    /// Uses this computer's login: `cargo test … real_usage -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "asks opencode.ai with this computer's login"]
    async fn real_usage() {
        println!("{}", fetch(default_data_dir()).await.unwrap());
    }
}
