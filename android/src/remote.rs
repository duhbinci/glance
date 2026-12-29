//! Direct HTTPS sources for the AI Usages and Ship pages.
//!
//! * OpenCode Go: `GET https://opencode.ai/inference/go/v1/usage` with the
//!   user's Go API key (documented at <https://opencode.ai/docs/go/>).
//! * GitHub: one GraphQL search query plus Actions runs per repository, with a
//!   personal access token.
//!
//! Keys live in the platform secret store and never appear in errors, logs or
//! debug output. A single background thread refreshes both sources on the
//! Settings auto-refresh interval, or straight away after a key is saved.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use glance_calendar::SecretString;
use glance_calendar::{BlockingHttpClient, HttpError, HttpRequest, HttpResponse, HttpTransport};
use glance_core::Timestamp;
use glance_core::settings::RefreshSettings;
use serde_json::Value;

use crate::secret_store::{SecretStore, named_secret_store};
use crate::work::{
    FailedAction, GithubWork, MyPullRequest, ReviewRequest, ShipData, ShippedPullRequest,
};

/// OpenCode Go usage endpoint.
pub const OPENCODE_USAGE_URL: &str = "https://opencode.ai/inference/go/v1/usage";
/// GitHub GraphQL endpoint.
pub const GITHUB_GRAPHQL_URL: &str = "https://api.github.com/graphql";
const GITHUB_API: &str = "https://api.github.com";
/// Shortest wait before retrying a source after a failure or a rate limit,
/// however short the auto-refresh interval is.
pub const BACKOFF_FLOOR: Duration = Duration::from_secs(5 * 60);
/// Largest response body accepted from either service.
pub const MAX_BODY_BYTES: usize = 1024 * 1024;
const MAX_KEY_CHARS: usize = 512;
const MAX_TEXT_CHARS: usize = 140;
const MAX_RUN_REPOS: usize = 4;

/// Which stored key a call refers to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyKind {
    /// OpenCode Go API key.
    OpenCodeGo,
    /// GitHub personal access token.
    Github,
}

impl KeyKind {
    fn file_stem(self) -> &'static str {
        match self {
            Self::OpenCodeGo => "opencode-go-key",
            Self::Github => "github-token",
        }
    }
}

/// Why a fetch failed. Messages are safe to show and never contain keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FetchError {
    /// HTTP 401: the key or token was refused.
    Rejected,
    /// HTTP 403 or a GraphQL FORBIDDEN error, with what is missing.
    Forbidden(String),
    /// Rate limited; retry no sooner than this Unix second, when known.
    RateLimited(Option<i64>),
    /// Network, TLS, size or parse problem.
    Other(String),
}

impl FetchError {
    /// Text for the pages and Settings; `rejected` is used for a 401.
    pub fn message(&self, rejected: &str) -> String {
        match self {
            Self::Rejected => rejected.to_owned(),
            Self::Forbidden(text) => text.clone(),
            Self::RateLimited(_) => "Rate limited; trying again later.".to_owned(),
            Self::Other(text) => text.clone(),
        }
    }
}

fn clip(text: &str, max: usize) -> String {
    let cleaned: String = text
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.chars().count() <= max {
        trimmed.to_owned()
    } else {
        let mut out: String = trimmed.chars().take(max.saturating_sub(1)).collect();
        out.push('\u{2026}');
        out
    }
}

fn http_error_text(error: &HttpError) -> String {
    match error {
        HttpError::Timeout => "Timed out reaching the service.".to_owned(),
        other => clip(&format!("Network error: {other}"), MAX_TEXT_CHARS),
    }
}

/// Checks a pasted key: printable ASCII, no spaces, bounded length.
pub fn validate_key(raw: &str) -> Result<String, &'static str> {
    let key = raw.trim();
    if key.is_empty() {
        return Err("Paste a key first.");
    }
    if key.chars().count() > MAX_KEY_CHARS {
        return Err("That key is too long.");
    }
    if !key.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err("Keys contain only letters, digits and symbols, no spaces.");
    }
    Ok(key.to_owned())
}

/// Shows only the last four characters of a stored key.
pub fn mask_key(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    if chars.len() <= 4 {
        return "\u{2022}\u{2022}\u{2022}\u{2022}".to_owned();
    }
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("\u{2022}\u{2022}\u{2022}\u{2022}{tail}")
}

fn read_body(response: &HttpResponse) -> Result<Value, FetchError> {
    if response.body.len() > MAX_BODY_BYTES {
        return Err(FetchError::Other("Response was too large.".to_owned()));
    }
    serde_json::from_slice(&response.body)
        .map_err(|_| FetchError::Other("Response was not valid JSON.".to_owned()))
}

fn error_message(body: &[u8]) -> Option<String> {
    if body.len() > MAX_BODY_BYTES {
        return None;
    }
    let value: Value = serde_json::from_slice(body).ok()?;
    let text = value
        .pointer("/error/message")
        .or_else(|| value.get("message"))
        .and_then(Value::as_str)?;
    Some(clip(text, MAX_TEXT_CHARS))
}

// ---------------------------------------------------------------- OpenCode Go

/// One OpenCode Go meter as documented: percent used, status and reset time.
#[derive(Clone, Debug, PartialEq)]
pub struct GoMeter {
    /// `rolling`, `weekly` or `monthly`.
    pub key: String,
    /// Percent used, 0..=100.
    pub percent: f64,
    /// True when status is `rate-limited`.
    pub limited: bool,
    /// Reset instant, if it parsed.
    pub resets_at: Option<Timestamp>,
}

/// Parsed OpenCode Go usage: rolling 5-hour, weekly and monthly meters.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GoUsage {
    /// Meters in display order.
    pub meters: Vec<GoMeter>,
}

/// Parses the `/v1/usage` body. Unknown fields are ignored.
pub fn parse_go_usage(value: &Value) -> Result<GoUsage, FetchError> {
    let root = ["usage", "data"]
        .iter()
        .find_map(|key| value.get(*key).filter(|inner| inner.is_object()))
        .unwrap_or(value);
    let mut meters = Vec::new();
    for key in ["rolling", "weekly", "monthly"] {
        let Some(meter) = root.get(key).filter(|meter| meter.is_object()) else {
            continue;
        };
        let percent = meter
            .get("percent")
            .and_then(Value::as_f64)
            .filter(|pct| pct.is_finite())
            .unwrap_or(0.0)
            .clamp(0.0, 100.0);
        let limited = meter.get("status").and_then(Value::as_str) == Some("rate-limited");
        let resets_at = meter
            .get("resetsAt")
            .and_then(Value::as_str)
            .and_then(|text| text.parse::<Timestamp>().ok());
        meters.push(GoMeter {
            key: key.to_owned(),
            percent,
            limited,
            resets_at,
        });
    }
    if meters.is_empty() {
        return Err(FetchError::Other(
            "OpenCode Go sent no usage meters.".to_owned(),
        ));
    }
    Ok(GoUsage { meters })
}

/// Calls the OpenCode Go usage endpoint.
pub fn fetch_go_usage(
    transport: &dyn HttpTransport,
    key: &SecretString,
) -> Result<GoUsage, FetchError> {
    let request = HttpRequest::get(OPENCODE_USAGE_URL)
        .header("Authorization", format!("Bearer {}", key.as_str()))
        .header("Accept", "application/json");
    let response = transport
        .send(&request)
        .map_err(|error| FetchError::Other(http_error_text(&error)))?;
    match response.status {
        200..=299 => parse_go_usage(&read_body(&response)?),
        401 => Err(FetchError::Rejected),
        403 => Err(FetchError::Forbidden(
            error_message(&response.body)
                .unwrap_or_else(|| "This key has no OpenCode Go subscription.".to_owned()),
        )),
        429 => Err(FetchError::RateLimited(retry_after(&response))),
        status => Err(FetchError::Other(format!(
            "OpenCode Go returned HTTP {status}."
        ))),
    }
}

// --------------------------------------------------------------------- GitHub

const GITHUB_QUERY: &str = "query($rr:String!,$mine:String!,$merged:String!){\
rr:search(type:ISSUE,first:5,query:$rr){nodes{...P}}\
mine:search(type:ISSUE,first:5,query:$mine){nodes{...P}}\
merged:search(type:ISSUE,first:8,query:$merged){nodes{...on PullRequest{title number mergedAt \
repository{name nameWithOwner} mergeCommit{statusCheckRollup{state}}}}}}\
fragment P on PullRequest{title number reviewDecision repository{name nameWithOwner} \
commits(last:1){nodes{commit{statusCheckRollup{state}}}}}";

/// Everything the Ship page needs from GitHub.
#[derive(Clone, Debug, PartialEq)]
pub struct GithubSnapshot {
    /// Review queue and the user's open PRs.
    pub work: GithubWork,
    /// Merged PRs and failed runs.
    pub ship: ShipData,
}

fn date_only(instant: Timestamp) -> String {
    let text = instant.to_string();
    text.get(..10).unwrap_or(&text).to_owned()
}

fn whole_seconds(instant: Timestamp) -> String {
    Timestamp::from_second(instant.as_second())
        .unwrap_or(instant)
        .to_string()
}

/// Builds the GraphQL request body for `now`.
pub fn github_query_body(now: Timestamp) -> String {
    let week_ago =
        Timestamp::from_second(now.as_second().saturating_sub(7 * 86_400)).unwrap_or(now);
    serde_json::json!({
        "query": GITHUB_QUERY,
        "variables": {
            "rr": "is:pr is:open archived:false review-requested:@me sort:updated-desc",
            "mine": "is:pr is:open archived:false author:@me sort:updated-desc",
            "merged": format!(
                "is:pr is:merged author:@me merged:>={} sort:updated-desc",
                date_only(week_ago)
            ),
        }
    })
    .to_string()
}

fn github_request(method: &str, url: &str, token: &SecretString) -> HttpRequest {
    HttpRequest::new(method, url)
        .header("Authorization", format!("Bearer {}", token.as_str()))
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
}

fn retry_after(response: &HttpResponse) -> Option<i64> {
    let now = Timestamp::now().as_second();
    if let Some(seconds) = response
        .header("retry-after")
        .and_then(|text| text.trim().parse::<i64>().ok())
    {
        return Some(now.saturating_add(seconds.clamp(0, 3600)));
    }
    response
        .header("x-ratelimit-reset")
        .and_then(|text| text.trim().parse::<i64>().ok())
        .map(|reset| reset.clamp(now, now.saturating_add(3600)))
}

/// Friendly names for GitHub's `X-Accepted-GitHub-Permissions` values.
fn permission_label(raw: &str) -> String {
    let names: Vec<String> = raw
        .split([',', ';'])
        .filter_map(|pair| {
            let (name, level) = pair.trim().split_once('=')?;
            let pretty = match name.trim() {
                "pull_requests" => "Pull requests",
                "actions" => "Actions",
                "statuses" => "Commit statuses",
                "checks" => "Checks",
                "metadata" => "Metadata",
                "contents" => "Contents",
                other => other,
            };
            let level = if level.trim() == "read" {
                "Read".to_owned()
            } else {
                clip(level, 16)
            };
            Some(format!("{pretty}: {level}"))
        })
        .collect();
    clip(&names.join(", "), MAX_TEXT_CHARS)
}

/// Maps a non-success GitHub response to a FetchError. `needed` names the
/// permission this call needs when GitHub does not say.
pub fn github_failure(response: &HttpResponse, needed: &str) -> FetchError {
    match response.status {
        401 => FetchError::Rejected,
        403 | 429 => {
            let out_of_quota = response.header("x-ratelimit-remaining").map(str::trim) == Some("0")
                || response.header("retry-after").is_some()
                || response.status == 429;
            if out_of_quota {
                return FetchError::RateLimited(retry_after(response));
            }
            let permission = response
                .header("x-accepted-github-permissions")
                .map(permission_label)
                .filter(|label| !label.is_empty())
                .unwrap_or_else(|| needed.to_owned());
            FetchError::Forbidden(format!("Token is missing permission: {permission}"))
        }
        status => FetchError::Other(format!("GitHub returned HTTP {status}.")),
    }
}

fn text_at<'a>(value: &'a Value, pointer: &str) -> &'a str {
    value.pointer(pointer).and_then(Value::as_str).unwrap_or("")
}

fn rollup_state(value: Option<&Value>) -> String {
    value
        .and_then(|rollup| rollup.get("state"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

fn nodes<'a>(data: &'a Value, alias: &str) -> impl Iterator<Item = &'a Value> {
    data.pointer(&format!("/{alias}/nodes"))
        .and_then(Value::as_array)
        .map(|nodes| nodes.as_slice())
        .unwrap_or(&[])
        .iter()
        .filter(|node| node.get("number").and_then(Value::as_u64).is_some())
}

fn last_commit_state(node: &Value) -> String {
    let commit_nodes = node.pointer("/commits/nodes").and_then(Value::as_array);
    rollup_state(
        commit_nodes
            .and_then(|list| list.last())
            .and_then(|last| last.pointer("/commit/statusCheckRollup")),
    )
}

/// Parsed GraphQL result plus the repositories to check for failed runs.
#[derive(Clone, Debug, PartialEq)]
pub struct GithubPulls {
    /// Review queue and the user's open PRs.
    pub work: GithubWork,
    /// Merged PRs from the last week, newest first.
    pub shipped: Vec<ShippedPullRequest>,
    /// `owner/name` of repositories seen, deduplicated.
    pub repos: Vec<String>,
}

/// Parses the GraphQL search response.
pub fn parse_github_pulls(value: &Value) -> Result<GithubPulls, FetchError> {
    let data = value.get("data").filter(|data| data.is_object());
    if let Some(first) = value
        .get("errors")
        .and_then(Value::as_array)
        .and_then(|errors| errors.first())
    {
        let kind = text_at(first, "/type");
        if kind == "FORBIDDEN" {
            return Err(FetchError::Forbidden(
                "Token is missing permission: Pull requests: Read".to_owned(),
            ));
        }
        if data.is_none() {
            return Err(FetchError::Other(clip(
                &format!("GitHub: {}", text_at(first, "/message")),
                MAX_TEXT_CHARS,
            )));
        }
    }
    let Some(data) = data else {
        return Err(FetchError::Other("GitHub sent no data.".to_owned()));
    };
    let mut repos: Vec<String> = Vec::new();
    let mut remember = |nwo: &str| {
        if !nwo.is_empty() && nwo.len() <= 200 && !repos.iter().any(|seen| seen == nwo) {
            repos.push(nwo.to_owned());
        }
    };
    let review_requests = nodes(data, "rr")
        .map(|node| ReviewRequest {
            title: clip(text_at(node, "/title"), MAX_TEXT_CHARS),
            repo: clip(text_at(node, "/repository/name"), 60),
            number: node.get("number").and_then(Value::as_u64).unwrap_or(0),
            ci: last_commit_state(node),
        })
        .collect();
    let my_prs = nodes(data, "mine")
        .map(|node| {
            remember(text_at(node, "/repository/nameWithOwner"));
            MyPullRequest {
                title: clip(text_at(node, "/title"), MAX_TEXT_CHARS),
                repo: clip(text_at(node, "/repository/name"), 60),
                number: node.get("number").and_then(Value::as_u64).unwrap_or(0),
                review: text_at(node, "/reviewDecision").to_owned(),
                ci: last_commit_state(node),
            }
        })
        .collect();
    let mut shipped: Vec<ShippedPullRequest> = nodes(data, "merged")
        .filter_map(|node| {
            let at = text_at(node, "/mergedAt").parse::<Timestamp>().ok()?;
            remember(text_at(node, "/repository/nameWithOwner"));
            let state = rollup_state(node.pointer("/mergeCommit/statusCheckRollup"));
            let deploy = match state.as_str() {
                "SUCCESS" => "success",
                "FAILURE" | "ERROR" => "failure",
                "PENDING" | "EXPECTED" => "running",
                _ => "none",
            };
            Some(ShippedPullRequest {
                title: clip(text_at(node, "/title"), MAX_TEXT_CHARS),
                repo: clip(text_at(node, "/repository/name"), 60),
                number: node.get("number").and_then(Value::as_u64).unwrap_or(0),
                at,
                deploy: deploy.to_owned(),
            })
        })
        .collect();
    shipped.sort_by_key(|pull| std::cmp::Reverse(pull.at));
    Ok(GithubPulls {
        work: GithubWork {
            review_requests,
            my_prs,
            error: None,
        },
        shipped,
        repos,
    })
}

/// Parses one `/actions/runs` page into failed runs.
pub fn parse_failed_runs(value: &Value, repo_name: &str) -> Vec<FailedAction> {
    value
        .get("workflow_runs")
        .and_then(Value::as_array)
        .map(|runs| runs.as_slice())
        .unwrap_or(&[])
        .iter()
        .filter(|run| {
            matches!(
                run.get("conclusion").and_then(Value::as_str),
                Some("failure" | "timed_out" | "startup_failure")
            )
        })
        .filter_map(|run| {
            let at = text_at(run, "/run_started_at")
                .parse::<Timestamp>()
                .or_else(|_| text_at(run, "/created_at").parse::<Timestamp>())
                .ok()?;
            Some(FailedAction {
                name: clip(text_at(run, "/name"), MAX_TEXT_CHARS),
                repo: clip(repo_name, 60),
                branch: clip(text_at(run, "/head_branch"), 60),
                at,
            })
        })
        .collect()
}

fn valid_repo_path(nwo: &str) -> bool {
    let ok = |part: Option<&str>| {
        part.is_some_and(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        })
    };
    let mut parts = nwo.split('/');
    ok(parts.next()) && ok(parts.next()) && parts.next().is_none()
}

/// Fetches PRs with GraphQL, then failed Actions runs for up to four repos.
pub fn fetch_github(
    transport: &dyn HttpTransport,
    token: &SecretString,
    now: Timestamp,
) -> Result<GithubSnapshot, FetchError> {
    let request = github_request("POST", GITHUB_GRAPHQL_URL, token)
        .header("Content-Type", "application/json")
        .body(github_query_body(now).into_bytes());
    let response = transport
        .send(&request)
        .map_err(|error| FetchError::Other(http_error_text(&error)))?;
    if !(200..=299).contains(&response.status) {
        return Err(github_failure(&response, "Pull requests: Read"));
    }
    let pulls = parse_github_pulls(&read_body(&response)?)?;

    let since = whole_seconds(
        Timestamp::from_second(now.as_second().saturating_sub(86_400)).unwrap_or(now),
    );
    let mut failed = Vec::new();
    let mut runs_error = None;
    for nwo in pulls
        .repos
        .iter()
        .filter(|nwo| valid_repo_path(nwo))
        .take(MAX_RUN_REPOS)
    {
        let url = format!(
            "{GITHUB_API}/repos/{nwo}/actions/runs?status=failure&per_page=5&created=%3E%3D{}",
            since.replace(':', "%3A")
        );
        let response = match transport.send(&github_request("GET", &url, token)) {
            Ok(response) => response,
            Err(error) => {
                runs_error = Some(FetchError::Other(http_error_text(&error)));
                continue;
            }
        };
        if !(200..=299).contains(&response.status) {
            let error = github_failure(&response, "Actions: Read");
            if matches!(error, FetchError::Rejected | FetchError::RateLimited(_)) {
                return Err(error);
            }
            runs_error = Some(error);
            continue;
        }
        let repo_name = nwo.rsplit('/').next().unwrap_or(nwo);
        if let Ok(value) = read_body(&response) {
            failed.extend(parse_failed_runs(&value, repo_name));
        }
    }
    failed.sort_by_key(|run| std::cmp::Reverse(run.at));
    let mut work = pulls.work;
    if let Some(error) = runs_error {
        work.error = Some(error.message("Token rejected"));
    }
    Ok(GithubSnapshot {
        work,
        ship: ShipData {
            shipped: pulls.shipped,
            failed,
            error: None,
        },
    })
}

// ------------------------------------------------------------ shared snapshot

/// State of one source as shown on the pages and in Settings.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum SourceState<T> {
    /// No key stored.
    #[default]
    NoKey,
    /// Key stored, first fetch not finished.
    Loading,
    /// Last fetch worked.
    Ready(T, Timestamp),
    /// Last fetch failed; earlier data kept when there was some.
    Failed(String, Option<(T, Timestamp)>),
}

impl<T: Clone> SourceState<T> {
    /// Latest good data and when it arrived.
    pub fn data(&self) -> Option<(&T, Timestamp)> {
        match self {
            Self::Ready(data, at) | Self::Failed(_, Some((data, at))) => Some((data, *at)),
            _ => None,
        }
    }

    /// Error text of the last fetch, if it failed.
    pub fn error(&self) -> Option<&str> {
        match self {
            Self::Failed(message, _) => Some(message),
            _ => None,
        }
    }

    fn fail(&self, message: String) -> Self {
        let keep = self.data().map(|(data, at)| (data.clone(), at));
        Self::Failed(message, keep)
    }
}

/// Everything the pages read on each refresh.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RemoteSnapshot {
    /// OpenCode Go usage.
    pub opencode: SourceState<GoUsage>,
    /// GitHub work and ship data.
    pub github: SourceState<GithubSnapshot>,
    /// Masked OpenCode key, when stored.
    pub opencode_mask: Option<String>,
    /// Masked GitHub token, when stored.
    pub github_mask: Option<String>,
}

fn snapshot_slot() -> &'static Mutex<RemoteSnapshot> {
    static SLOT: OnceLock<Mutex<RemoteSnapshot>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(RemoteSnapshot::default()))
}

fn lock_snapshot() -> MutexGuard<'static, RemoteSnapshot> {
    snapshot_slot()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Preview only: replaces the OpenCode Go state shown by the pages.
pub fn set_preview_opencode(state: SourceState<GoUsage>) {
    lock_snapshot().opencode = state;
}

/// Current copy of the shared snapshot.
pub fn snapshot() -> RemoteSnapshot {
    lock_snapshot().clone()
}

// ------------------------------------------------------------- key storage

/// Stores both keys in the platform secret store, one file each.
pub struct KeyStore {
    dir: Option<PathBuf>,
}

impl KeyStore {
    /// Uses `dir` for the encrypted key files; `None` keeps nothing.
    pub fn new(dir: Option<&Path>) -> Self {
        Self {
            dir: dir.map(Path::to_path_buf),
        }
    }

    fn store(&self, kind: KeyKind) -> Option<Box<dyn SecretStore>> {
        self.dir
            .as_deref()
            .map(|dir| named_secret_store(dir, kind.file_stem()))
    }

    /// Loads a key, or `None` when absent or unreadable.
    pub fn load(&self, kind: KeyKind) -> Option<SecretString> {
        let text = SecretString::new(self.store(kind)?.load().ok().flatten()?);
        let key = text.as_str().trim();
        (!key.is_empty()).then(|| SecretString::new(key))
    }

    /// Validates and saves a key.
    pub fn save(&self, kind: KeyKind, raw: &str) -> Result<(), String> {
        let key = SecretString::new(validate_key(raw)?);
        let store = self
            .store(kind)
            .ok_or_else(|| "No private storage on this device.".to_owned())?;
        let _io = lock_key_io();
        store
            .save(key.as_str())
            .map_err(|_| "Could not save the key securely.".to_owned())
    }

    /// Deletes a key.
    pub fn remove(&self, kind: KeyKind) -> Result<(), String> {
        let _io = lock_key_io();
        match self.store(kind) {
            Some(store) => store
                .clear()
                .map_err(|_| "Could not remove the key.".to_owned()),
            None => Ok(()),
        }
    }
}

// ------------------------------------------------------------------ worker

/// Minutes between healthy fetches, copied from the Settings auto-refresh
/// interval. Neither provider needs a longer clamp: OpenCode Go documents no
/// request limit for its usage endpoint (<https://opencode.ai/docs/go/>), and a
/// one minute GitHub cadence (one GraphQL query and at most `MAX_RUN_REPOS`
/// REST calls) stays far below the hourly limit of 5,000.
static INTERVAL_MINUTES: AtomicU32 = AtomicU32::new(5);

/// Sets the healthy cadence. Call [`RemoteWorker::reschedule`] afterwards to
/// apply it to a wait already in progress.
pub fn set_refresh_minutes(minutes: u32) {
    let settings = RefreshSettings {
        interval_minutes: minutes,
    };
    INTERVAL_MINUTES.store(settings.effective_minutes(), Ordering::Relaxed);
}

fn refresh_interval() -> Duration {
    Duration::from_secs(u64::from(INTERVAL_MINUTES.load(Ordering::Relaxed)) * 60)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wake {
    /// Fetch both sources now.
    Fetch,
    /// Work out the due times again; fetch only what is due.
    Reschedule,
}

/// Handle used by Settings to wake the worker after a change.
#[derive(Clone)]
pub struct RemoteWorker {
    wake: Sender<Wake>,
}

impl RemoteWorker {
    /// Asks the worker to re-read keys and fetch now.
    pub fn wake(&self) {
        let _ = self.wake.send(Wake::Fetch);
    }

    /// Applies a changed refresh interval without forcing a fetch.
    pub fn reschedule(&self) {
        let _ = self.wake.send(Wake::Reschedule);
    }
}

/// When one source was last tried, and the backoff if that try failed.
#[derive(Clone, Copy)]
struct Schedule {
    fetched: Instant,
    backoff: Option<Duration>,
}

impl Schedule {
    fn due_now() -> Self {
        Self {
            fetched: Instant::now(),
            backoff: Some(Duration::ZERO),
        }
    }

    /// A healthy source follows `interval`; a failed one keeps its backoff.
    fn due(&self, interval: Duration) -> Instant {
        self.fetched + self.backoff.unwrap_or(interval)
    }
}

struct Due {
    opencode: Schedule,
    github: Schedule,
}

/// Held while a key file is written, and from reading the keys to publishing their masks, so a
/// slow refresh can neither read a half-written key nor overwrite a newer mask. Never taken on
/// the UI thread.
fn lock_key_io() -> MutexGuard<'static, ()> {
    static KEY_IO: Mutex<()> = Mutex::new(());
    KEY_IO
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Re-reads both keys, updates the masks and resets sources whose key went away.
pub fn refresh_masks(keys: &KeyStore) -> (Option<SecretString>, Option<SecretString>) {
    let _io = lock_key_io();
    let opencode = keys.load(KeyKind::OpenCodeGo);
    let github = keys.load(KeyKind::Github);
    let mut snap = lock_snapshot();
    snap.opencode_mask = opencode.as_ref().map(|key| mask_key(key.as_str()));
    snap.github_mask = github.as_ref().map(|key| mask_key(key.as_str()));
    if opencode.is_none() {
        snap.opencode = SourceState::NoKey;
    } else if snap.opencode == SourceState::NoKey {
        snap.opencode = SourceState::Loading;
    }
    if github.is_none() {
        snap.github = SourceState::NoKey;
    } else if snap.github == SourceState::NoKey {
        snap.github = SourceState::Loading;
    }
    (opencode, github)
}

fn delay_for(error: &FetchError) -> Duration {
    match error {
        FetchError::RateLimited(Some(reset)) => {
            let wait = reset
                .saturating_sub(Timestamp::now().as_second())
                .clamp(60, 3600);
            Duration::from_secs(u64::try_from(wait).unwrap_or(3600)).max(BACKOFF_FLOOR)
        }
        _ => BACKOFF_FLOOR,
    }
}

fn run_once(
    transport: &dyn HttpTransport,
    keys: &KeyStore,
    due: &mut Due,
    force: bool,
    interval: Duration,
) {
    let (opencode, github) = refresh_masks(keys);
    let now = Instant::now();
    if let Some(key) = opencode
        && (force || now >= due.opencode.due(interval))
    {
        let result = fetch_go_usage(transport, &key);
        let mut backoff = None;
        let mut snap = lock_snapshot();
        snap.opencode = match result {
            Ok(usage) => SourceState::Ready(usage, Timestamp::now()),
            Err(error) => {
                backoff = Some(delay_for(&error));
                snap.opencode.fail(error.message("Key rejected"))
            }
        };
        due.opencode = Schedule {
            fetched: Instant::now(),
            backoff,
        };
    }
    if let Some(token) = github
        && (force || now >= due.github.due(interval))
    {
        let result = fetch_github(transport, &token, Timestamp::now());
        let mut backoff = None;
        let mut snap = lock_snapshot();
        snap.github = match result {
            Ok(data) => SourceState::Ready(data, Timestamp::now()),
            Err(error) => {
                backoff = Some(delay_for(&error));
                snap.github.fail(error.message("Token rejected"))
            }
        };
        due.github = Schedule {
            fetched: Instant::now(),
            backoff,
        };
    }
}

fn worker_loop(keys: KeyStore, wake: Receiver<Wake>) {
    let Ok(client) = BlockingHttpClient::new() else {
        // Still publish the masks so Settings shows the saved keys.
        refresh_masks(&keys);
        return;
    };
    let mut due = Due {
        opencode: Schedule::due_now(),
        github: Schedule::due_now(),
    };
    let mut force = true;
    loop {
        run_once(&client, &keys, &mut due, force, refresh_interval());
        let interval = refresh_interval();
        let next = due.opencode.due(interval).min(due.github.due(interval));
        let wait = next
            .saturating_duration_since(Instant::now())
            .max(Duration::from_secs(5));
        match wake.recv_timeout(wait) {
            Ok(first) => {
                let queued: Vec<Wake> = std::iter::once(first).chain(wake.try_iter()).collect();
                force = queued.contains(&Wake::Fetch);
            }
            Err(RecvTimeoutError::Timeout) => force = false,
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Starts the background worker for `dir`. Returns `None` without storage.
pub fn start(dir: Option<&Path>) -> Option<RemoteWorker> {
    let dir = dir?.to_path_buf();
    let (wake, receiver) = channel();
    std::thread::Builder::new()
        .name("glance-remote".to_owned())
        .spawn(move || worker_loop(KeyStore::new(Some(&dir)), receiver))
        .ok()?;
    Some(RemoteWorker { wake })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Fake {
        responses: RefCell<Vec<HttpResponse>>,
        seen: RefCell<Vec<HttpRequest>>,
    }

    impl Fake {
        fn new(responses: Vec<HttpResponse>) -> Self {
            Self {
                responses: RefCell::new(responses),
                seen: RefCell::new(Vec::new()),
            }
        }
    }

    impl HttpTransport for Fake {
        fn send(&self, request: &HttpRequest) -> Result<HttpResponse, HttpError> {
            self.seen.borrow_mut().push(request.clone());
            let mut responses = self.responses.borrow_mut();
            if responses.is_empty() {
                return Err(HttpError::Timeout);
            }
            Ok(responses.remove(0))
        }
    }

    fn response(status: u16, headers: &[(&str, &str)], body: &str) -> HttpResponse {
        HttpResponse {
            status,
            headers: headers
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            body: body.as_bytes().to_vec(),
        }
    }

    const GO_BODY: &str = r#"{"rolling":{"status":"ok","percent":12,"resetsAt":"2026-12-19T15:00:00.000Z"},
        "weekly":{"status":"ok","percent":40,"resetsAt":"2026-12-22T00:00:00.000Z"},
        "monthly":{"status":"rate-limited","percent":100,"resetsAt":"2027-01-01T00:00:00.000Z"}}"#;

    #[test]
    fn parses_documented_go_usage() {
        let usage = parse_go_usage(&serde_json::from_str(GO_BODY).unwrap()).unwrap();
        assert_eq!(usage.meters.len(), 3);
        assert_eq!(usage.meters[0].key, "rolling");
        assert_eq!(usage.meters[0].percent, 12.0);
        assert!(!usage.meters[0].limited);
        assert!(usage.meters[2].limited);
        assert!(usage.meters[1].resets_at.is_some());
    }

    #[test]
    fn go_usage_tolerates_bad_fields_and_rejects_empty() {
        let value =
            serde_json::json!({"weekly":{"percent":"x","resetsAt":7},"rolling":{"percent":250}});
        let usage = parse_go_usage(&value).unwrap();
        assert_eq!(usage.meters[0].percent, 100.0);
        assert_eq!(usage.meters[1].percent, 0.0);
        assert_eq!(usage.meters[1].resets_at, None);
        assert!(parse_go_usage(&serde_json::json!({"x":1})).is_err());
        assert!(parse_go_usage(&serde_json::json!([1, 2])).is_err());
    }

    #[test]
    fn go_fetch_sends_bearer_and_maps_errors() {
        let key = SecretString::new("sk-test-value-1234");
        let fake = Fake::new(vec![
            response(200, &[], GO_BODY),
            response(401, &[], "{}"),
            response(
                403,
                &[],
                r#"{"type":"error","error":{"type":"EntitlementError","message":"OpenCode Go subscription required."}}"#,
            ),
            response(500, &[], "oops"),
        ]);
        assert!(fetch_go_usage(&fake, &key).is_ok());
        assert_eq!(fetch_go_usage(&fake, &key), Err(FetchError::Rejected));
        assert_eq!(
            fetch_go_usage(&fake, &key),
            Err(FetchError::Forbidden(
                "OpenCode Go subscription required.".to_owned()
            ))
        );
        let other = fetch_go_usage(&fake, &key).unwrap_err();
        assert!(!format!("{other:?}").contains("sk-test"));
        let seen = fake.seen.borrow();
        assert_eq!(seen[0].url, OPENCODE_USAGE_URL);
        assert_eq!(
            seen[0].header_value("authorization"),
            Some("Bearer sk-test-value-1234")
        );
    }

    #[test]
    fn oversized_body_is_refused() {
        let big = format!("{{\"pad\":\"{}\"}}", "a".repeat(MAX_BODY_BYTES + 10));
        let fake = Fake::new(vec![response(200, &[], &big)]);
        assert!(matches!(
            fetch_go_usage(&fake, &SecretString::new("k")),
            Err(FetchError::Other(_))
        ));
    }

    #[test]
    fn keys_are_validated_and_masked() {
        assert!(validate_key("  ").is_err());
        assert!(validate_key("has space").is_err());
        assert!(validate_key("line\nbreak").is_err());
        assert!(validate_key(&"a".repeat(600)).is_err());
        assert_eq!(validate_key("  ghp_abc123  ").unwrap(), "ghp_abc123");
        assert_eq!(
            mask_key("ghp_abcdef9876"),
            "\u{2022}\u{2022}\u{2022}\u{2022}9876"
        );
        assert_eq!(mask_key("abc"), "\u{2022}\u{2022}\u{2022}\u{2022}");
    }

    const GH_BODY: &str = r#"{"data":{
      "rr":{"nodes":[{"title":"Add swipe","number":214,"reviewDecision":null,
        "repository":{"name":"phonebox","nameWithOwner":"me/phonebox"},
        "commits":{"nodes":[{"commit":{"statusCheckRollup":{"state":"SUCCESS"}}}]}}, {}]},
      "mine":{"nodes":[{"title":"Cache weather","number":134,"reviewDecision":"APPROVED",
        "repository":{"name":"glance","nameWithOwner":"me/glance"},
        "commits":{"nodes":[{"commit":{"statusCheckRollup":null}}]}}]},
      "merged":{"nodes":[
        {"title":"Old","number":1,"mergedAt":"2026-12-17T10:00:00Z","repository":{"name":"glance","nameWithOwner":"me/glance"},"mergeCommit":{"statusCheckRollup":{"state":"FAILURE"}}},
        {"title":"New","number":2,"mergedAt":"2026-12-19T10:00:00Z","repository":{"name":"site","nameWithOwner":"me/site"},"mergeCommit":null},
        {"title":"Bad date","number":3,"mergedAt":"nope","repository":{"name":"x","nameWithOwner":"me/x"}}]}}}"#;

    #[test]
    fn parses_github_pulls_and_repos() {
        let pulls = parse_github_pulls(&serde_json::from_str(GH_BODY).unwrap()).unwrap();
        assert_eq!(pulls.work.review_requests.len(), 1);
        assert_eq!(pulls.work.review_requests[0].ci, "SUCCESS");
        assert_eq!(pulls.work.my_prs[0].review, "APPROVED");
        assert_eq!(pulls.work.my_prs[0].ci, "");
        assert_eq!(pulls.shipped.len(), 2);
        assert_eq!(pulls.shipped[0].title, "New");
        assert_eq!(pulls.shipped[0].deploy, "none");
        assert_eq!(pulls.shipped[1].deploy, "failure");
        assert_eq!(
            pulls.repos,
            vec!["me/glance".to_owned(), "me/site".to_owned()]
        );
    }

    #[test]
    fn graphql_forbidden_names_the_permission() {
        let value = serde_json::json!({"data":null,"errors":[{"type":"FORBIDDEN","message":"Resource not accessible by personal access token"}]});
        assert_eq!(
            parse_github_pulls(&value),
            Err(FetchError::Forbidden(
                "Token is missing permission: Pull requests: Read".to_owned()
            ))
        );
        let other = serde_json::json!({"errors":[{"message":"bad"}]});
        assert!(matches!(
            parse_github_pulls(&other),
            Err(FetchError::Other(_))
        ));
    }

    #[test]
    fn github_status_mapping() {
        assert_eq!(
            github_failure(&response(401, &[], ""), "Actions: Read"),
            FetchError::Rejected
        );
        assert_eq!(
            github_failure(
                &response(
                    403,
                    &[("X-Accepted-GitHub-Permissions", "actions=read")],
                    ""
                ),
                "x"
            ),
            FetchError::Forbidden("Token is missing permission: Actions: Read".to_owned())
        );
        assert_eq!(
            github_failure(&response(403, &[], ""), "Actions: Read"),
            FetchError::Forbidden("Token is missing permission: Actions: Read".to_owned())
        );
        assert!(matches!(
            github_failure(
                &response(
                    403,
                    &[("x-ratelimit-remaining", "0"), ("x-ratelimit-reset", "1")],
                    ""
                ),
                "x"
            ),
            FetchError::RateLimited(Some(_))
        ));
        assert!(matches!(
            github_failure(&response(429, &[], ""), "x"),
            FetchError::RateLimited(_)
        ));
    }

    #[test]
    fn failed_runs_are_parsed_and_filtered() {
        let value = serde_json::json!({"workflow_runs":[
            {"name":"CI","head_branch":"main","conclusion":"failure","run_started_at":"2026-12-19T09:00:00Z"},
            {"name":"Lint","head_branch":"dev","conclusion":"success","run_started_at":"2026-12-19T09:00:00Z"},
            {"name":"Odd","conclusion":"failure","run_started_at":"bad"}]});
        let runs = parse_failed_runs(&value, "glance");
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].name, "CI");
        assert_eq!(runs[0].repo, "glance");
        assert!(parse_failed_runs(&serde_json::json!({}), "x").is_empty());
    }

    #[test]
    fn github_fetch_runs_graphql_then_actions() {
        let now: Timestamp = "2026-12-19T12:00:00Z".parse().unwrap();
        let runs = r#"{"workflow_runs":[{"name":"CI","head_branch":"main","conclusion":"failure","run_started_at":"2026-12-19T11:00:00Z"}]}"#;
        let fake = Fake::new(vec![
            response(200, &[], GH_BODY),
            response(200, &[], runs),
            response(403, &[], "{}"),
        ]);
        let snap = fetch_github(&fake, &SecretString::new("ghp_x"), now).unwrap();
        assert_eq!(snap.ship.failed.len(), 1);
        assert_eq!(
            snap.work.error.as_deref(),
            Some("Token is missing permission: Actions: Read")
        );
        let seen = fake.seen.borrow();
        assert_eq!(seen[0].method, "POST");
        assert_eq!(seen[0].url, GITHUB_GRAPHQL_URL);
        assert!(
            seen[1]
                .url
                .starts_with("https://api.github.com/repos/me/glance/actions/runs?")
        );
        assert!(
            seen[1]
                .url
                .contains("created=%3E%3D2026-12-18T12%3A00%3A00Z")
        );
        let body = String::from_utf8(seen[0].body.clone()).unwrap();
        assert!(body.contains("merged:>=2026-12-12"));
    }

    #[test]
    fn github_fetch_401_is_token_rejected() {
        let fake = Fake::new(vec![response(401, &[], "{}")]);
        let error = fetch_github(&fake, &SecretString::new("t"), Timestamp::now()).unwrap_err();
        assert_eq!(error.message("Token rejected"), "Token rejected");
    }

    #[test]
    fn repo_paths_are_checked() {
        assert!(valid_repo_path("me/glance.rs"));
        assert!(!valid_repo_path("me/.."));
        assert!(!valid_repo_path("me"));
        assert!(!valid_repo_path("a/b?c"));
        assert!(!valid_repo_path("a/b/c"));
    }

    #[test]
    fn healthy_sources_follow_the_interval_and_backoffs_do_not_shrink() {
        let minute = Duration::from_secs(60);
        let hour = Duration::from_secs(3600);
        let fetched = Instant::now();
        let healthy = Schedule {
            fetched,
            backoff: None,
        };
        assert_eq!(healthy.due(minute), fetched + minute);
        assert_eq!(healthy.due(hour), fetched + hour);

        for error in [
            FetchError::Rejected,
            FetchError::Other("offline".to_owned()),
            FetchError::RateLimited(None),
            FetchError::RateLimited(Some(0)),
        ] {
            let failed = Schedule {
                fetched,
                backoff: Some(delay_for(&error)),
            };
            assert_eq!(failed.due(minute), fetched + BACKOFF_FLOOR);
        }
        let reset = Timestamp::now().as_second() + 1800;
        assert!(delay_for(&FetchError::RateLimited(Some(reset))) > BACKOFF_FLOOR * 5);
    }

    #[test]
    fn key_store_round_trip() {
        let dir = std::env::temp_dir().join(format!("glance-keys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let keys = KeyStore::new(Some(&dir));
        assert!(keys.load(KeyKind::Github).is_none());
        keys.save(KeyKind::Github, " ghp_secret1234 ").unwrap();
        keys.save(KeyKind::OpenCodeGo, "oc-key-5678").unwrap();
        assert_eq!(
            keys.load(KeyKind::Github).unwrap().as_str(),
            "ghp_secret1234"
        );
        assert_eq!(
            keys.load(KeyKind::OpenCodeGo).unwrap().as_str(),
            "oc-key-5678"
        );
        assert!(keys.save(KeyKind::Github, "bad key").is_err());
        keys.remove(KeyKind::Github).unwrap();
        assert!(keys.load(KeyKind::Github).is_none());
        assert!(KeyStore::new(None).save(KeyKind::Github, "x").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
