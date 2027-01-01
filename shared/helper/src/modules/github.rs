//! GitHub module, shared by every OS.
//!
//! WP-B4 polls the GitHub API while a phone subscribes and publishes two topics,
//! both with a ten minute TTL:
//!
//! * `ship`: `{"shipped":[{"title":"","repo":"o/r","number":1,"at":0,"deploy":"none|running|ok|failed"}],
//!   "failed":[{"name":"","repo":"","branch":"","at":0}],"error":null}`
//! * `work`: `{"sessions":[],"github":{"reviewRequests":[{"title":"","repo":"","number":0,
//!   "ci":"pass|fail|pending|none"}],"myPrs":[{"title":"","repo":"","number":0,
//!   "review":"approved|changes|pending","ci":"pass|fail|pending|none"}],"error":null}}`
//!
//! The token comes from `token_file`, read once at startup, or from the GitHub
//! CLI's own login (`gh auth token`), asked before each fetch and not kept. It
//! is never logged and never sent anywhere but to GitHub. The
//! queries are the ones the phone uses when it talks to GitHub directly: one
//! GraphQL search for review requests, my open pull requests and merged pull
//! requests, then the Actions runs endpoint per repository for failed runs.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use glance_protocol::{Ident, Module as ModuleInfo, Topic};
use hyper::HeaderMap;
use serde::Serialize;
use serde_json::Value;
use zeroize::{Zeroize, Zeroizing};

use super::http::{self, HttpError, Reply, header};
use crate::module::{ActionPermission, BoxFuture, Module, ModuleContext};

const GITHUB_TOPICS: [&str; 2] = ["ship", "work"];
/// Gap between two fetches while a phone subscribes.
const POLL_INTERVAL: Duration = Duration::from_secs(120);
/// How long the phone keeps a published value.
const TOPIC_TTL: Duration = Duration::from_secs(600);
/// How long `gh` may take to give its token.
const GH_TIMEOUT: Duration = Duration::from_secs(10);
const GITHUB_API: &str = "https://api.github.com";
const GITHUB_GRAPHQL_URL: &str = "https://api.github.com/graphql";
const MAX_TEXT_CHARS: usize = 140;
const MAX_REPO_CHARS: usize = 60;
/// At most this many repositories are checked for failed Actions runs.
const MAX_RUN_REPOS: usize = 4;
/// The same GraphQL search the phone sends in `android/src/remote.rs`.
const GITHUB_QUERY: &str = "query($rr:String!,$mine:String!,$merged:String!){\
rr:search(type:ISSUE,first:5,query:$rr){nodes{...P}}\
mine:search(type:ISSUE,first:5,query:$mine){nodes{...P}}\
merged:search(type:ISSUE,first:8,query:$merged){nodes{...on PullRequest{title number mergedAt \
repository{name nameWithOwner} mergeCommit{statusCheckRollup{state}}}}}}\
fragment P on PullRequest{title number reviewDecision repository{name nameWithOwner} \
commits(last:1){nodes{commit{statusCheckRollup{state}}}}}";

/// Configuration for the GitHub module.
#[derive(Clone, Debug)]
pub struct GithubConfig {
    /// File holding the GitHub token, read once at startup. `None` uses the login of the
    /// GitHub CLI (`gh`) on this computer.
    pub token_file: Option<PathBuf>,
    /// Optional `owner/name` repositories to check for failed Actions runs.
    pub repos: Vec<String>,
}

/// GitHub module: `ship` and `work` topics from the GitHub API.
pub struct GithubModule {
    info: ModuleInfo,
    ship: Topic,
    work: Topic,
    client: GithubClient,
}

impl GithubModule {
    /// Creates the module. Fails when the token file is unusable, or when there is neither a
    /// token file nor the GitHub CLI.
    pub fn new(config: GithubConfig) -> Result<Self, &'static str> {
        let mut repos = Vec::with_capacity(config.repos.len());
        for repo in config.repos {
            let repo = repo.trim().to_owned();
            if !valid_repo_path(&repo) {
                return Err("github repos must look like owner/name");
            }
            if !repos.contains(&repo) {
                repos.push(repo);
            }
        }
        let token = match &config.token_file {
            Some(path) => TokenSource::File(Arc::new(read_token(path)?)),
            None => TokenSource::Cli(find_gh().ok_or("the GitHub CLI (gh) is not installed")?),
        };
        let id = Ident::parse("github").map_err(|_| "invalid github module id")?;
        let ship = Topic::parse(GITHUB_TOPICS[0]).map_err(|_| "invalid github topic")?;
        let work = Topic::parse(GITHUB_TOPICS[1]).map_err(|_| "invalid github topic")?;
        let info = ModuleInfo {
            id,
            topics: vec![ship.clone(), work.clone()],
            actions: Vec::new(),
        };
        Ok(Self {
            info,
            ship,
            work,
            client: GithubClient { token, repos },
        })
    }
}

/// Where the token comes from.
#[derive(Clone)]
enum TokenSource {
    File(Arc<Zeroizing<String>>),
    /// The `gh` program.
    Cli(PathBuf),
}

impl TokenSource {
    async fn read(&self) -> Result<Arc<Zeroizing<String>>, GithubError> {
        match self {
            Self::File(token) => Ok(Arc::clone(token)),
            Self::Cli(program) => cli_token(program).await.map(Arc::new),
        }
    }
}

/// The GitHub CLI: its usual places first, as an app started at login may have a short `PATH`.
fn find_gh() -> Option<PathBuf> {
    let name = if cfg!(windows) { "gh.exe" } else { "gh" };
    let mut folders: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        if let Some(programs) = std::env::var_os("ProgramFiles") {
            folders.push(PathBuf::from(programs).join("GitHub CLI"));
        }
    } else {
        folders.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from));
    }
    if let Some(path) = std::env::var_os("PATH") {
        // A relative entry would depend on the folder the helper was started in.
        folders.extend(std::env::split_paths(&path).filter(|folder| folder.is_absolute()));
    }
    folders
        .into_iter()
        .map(|folder| folder.join(name))
        .find(|program| program.is_file())
}

async fn cli_token(program: &Path) -> Result<Zeroizing<String>, GithubError> {
    let mut command = tokio::process::Command::new(program);
    command
        .args(["auth", "token", "--hostname", "github.com"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = tokio::time::timeout(GH_TIMEOUT, command.output())
        .await
        .map_err(|_| GithubError::SignedOut)?
        .map_err(|_| GithubError::SignedOut)?;
    let bytes = Zeroizing::new(output.stdout);
    let token = std::str::from_utf8(&bytes).unwrap_or_default().trim();
    let usable = !token.is_empty() && token.bytes().all(|byte| byte.is_ascii_graphic());
    if !output.status.success() || !usable {
        return Err(GithubError::SignedOut);
    }
    Ok(Zeroizing::new(token.to_owned()))
}

fn read_token(path: &Path) -> Result<Zeroizing<String>, &'static str> {
    let mut text = std::fs::read_to_string(path).map_err(|_| "could not read github token file")?;
    let token = Zeroizing::new(text.trim().to_owned());
    text.zeroize();
    if token.is_empty() {
        return Err("github token file is empty");
    }
    Ok(token)
}

impl Module for GithubModule {
    fn info(&self) -> ModuleInfo {
        self.info.clone()
    }

    fn action_permission(&self) -> ActionPermission {
        ActionPermission::Actions
    }

    fn run(&self, ctx: ModuleContext) -> BoxFuture<'_, ()> {
        let client = self.client.clone();
        let ship = self.ship.clone();
        let work = self.work.clone();
        Box::pin(async move {
            loop {
                tokio::select! {
                    () = ctx.wanted(&ship) => {}
                    () = ctx.wanted(&work) => {}
                }
                while ctx.is_wanted(&ship) || ctx.is_wanted(&work) {
                    let delay = poll_once(&client, &ctx, &ship, &work, now_ms()).await;
                    tokio::time::sleep(delay).await;
                }
            }
        })
    }
}

/// Fetches once, publishes to the wanted topics and returns the next delay.
async fn poll_once(
    client: &GithubClient,
    ctx: &ModuleContext,
    ship: &Topic,
    work: &Topic,
    now: i64,
) -> Duration {
    match client.fetch(now).await {
        Ok(fetched) => {
            let summary = summarize(&fetched.pulls, &fetched.failed, fetched.error.as_deref());
            publish(ctx, ship, work, &summary);
            fetched.backoff.unwrap_or(POLL_INTERVAL)
        }
        Err(error) => {
            let message = error.message();
            tracing::warn!(module = "github", error = %message, "github fetch failed");
            let summary = summarize(&Pulls::default(), &[], Some(&message));
            publish(ctx, ship, work, &summary);
            match error {
                GithubError::RateLimited(Some(seconds)) => Duration::from_secs(seconds),
                _ => POLL_INTERVAL,
            }
        }
    }
}

fn publish(ctx: &ModuleContext, ship: &Topic, work: &Topic, summary: &Summary) {
    if ctx.is_wanted(ship) {
        ctx.publish(ship, summary.ship.clone(), TOPIC_TTL);
    }
    if ctx.is_wanted(work) {
        ctx.publish(work, summary.work.clone(), TOPIC_TTL);
    }
}

#[derive(Clone)]
struct GithubClient {
    token: TokenSource,
    repos: Vec<String>,
}

struct Fetched {
    pulls: Pulls,
    failed: Vec<FailedRun>,
    error: Option<String>,
    backoff: Option<Duration>,
}

impl GithubClient {
    async fn fetch(&self, now_ms: i64) -> Result<Fetched, GithubError> {
        let pulls = parse_pulls(&self.graphql(now_ms).await?)?;
        let since = iso8601_seconds(now_ms.div_euclid(1000).saturating_sub(86_400));
        let mut targets = self.repos.clone();
        for repo in &pulls.repos {
            if targets.len() >= MAX_RUN_REPOS {
                break;
            }
            if valid_repo_path(repo) && !targets.contains(repo) {
                targets.push(repo.clone());
            }
        }
        targets.truncate(MAX_RUN_REPOS);
        let mut failed = Vec::new();
        let mut error = None;
        let mut backoff = None;
        for repo in targets {
            let url = format!(
                "{GITHUB_API}/repos/{repo}/actions/runs?status=failure&per_page=5&created=%3E%3D{}",
                since.replace(':', "%3A")
            );
            match self.get_json(&url).await {
                Ok(value) => failed.extend(parse_failed_runs(&value, short_repo(&repo))),
                Err(problem) => {
                    if let GithubError::RateLimited(seconds) = problem {
                        backoff = Some(Duration::from_secs(seconds.unwrap_or(120)));
                    }
                    error = Some(problem.message());
                }
            }
        }
        failed.sort_by_key(|run| std::cmp::Reverse(run.at));
        Ok(Fetched {
            pulls,
            failed,
            error,
            backoff,
        })
    }

    async fn graphql(&self, now_ms: i64) -> Result<Value, GithubError> {
        let body = github_query_body(now_ms).into_bytes();
        let reply = self
            .send(
                "POST",
                GITHUB_GRAPHQL_URL,
                "application/vnd.github+json",
                Some(body),
            )
            .await?;
        check(&reply)?;
        serde_json::from_slice(&reply.body).map_err(|_| GithubError::InvalidJson)
    }

    async fn get_json(&self, url: &str) -> Result<Value, GithubError> {
        let reply = self
            .send("GET", url, "application/vnd.github+json", None)
            .await?;
        check(&reply)?;
        serde_json::from_slice(&reply.body).map_err(|_| GithubError::InvalidJson)
    }

    async fn send(
        &self,
        method: &str,
        url: &str,
        accept: &str,
        body: Option<Vec<u8>>,
    ) -> Result<Reply, GithubError> {
        let token = self.token.read().await?;
        let authorization = Zeroizing::new(format!("Bearer {}", token.as_str()));
        let headers = [
            ("Accept", accept),
            ("X-GitHub-Api-Version", "2022-11-28"),
            ("Authorization", authorization.as_str()),
        ];
        Ok(http::send(method, url, &headers, body).await?)
    }
}

fn check(reply: &Reply) -> Result<(), GithubError> {
    match reply.status {
        200..=299 => Ok(()),
        401 => Err(GithubError::Rejected),
        403 | 429 => {
            let out_of_quota = reply.status == 429
                || header(&reply.headers, "retry-after").is_some()
                || header(&reply.headers, "x-ratelimit-remaining") == Some("0");
            if out_of_quota {
                Err(GithubError::RateLimited(retry_after(
                    &reply.headers,
                    now_ms().div_euclid(1000),
                )))
            } else {
                Err(GithubError::Forbidden(
                    "token is missing permission".to_owned(),
                ))
            }
        }
        status => Err(GithubError::Status(status)),
    }
}

/// Seconds to wait before retrying, from `Retry-After` or the rate limit reset.
fn retry_after(headers: &HeaderMap, now_secs: i64) -> Option<u64> {
    if let Some(seconds) =
        header(headers, "retry-after").and_then(|text| text.trim().parse::<i64>().ok())
    {
        return Some(seconds.clamp(60, 3600) as u64);
    }
    header(headers, "x-ratelimit-reset")
        .and_then(|text| text.trim().parse::<i64>().ok())
        .map(|reset| (reset - now_secs).clamp(60, 3600) as u64)
}

/// Error talking to GitHub. Messages never contain the token.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GithubError {
    /// The GitHub CLI has no login to use.
    #[error("run `gh auth login` on the computer")]
    SignedOut,
    /// HTTP 401.
    #[error("token rejected")]
    Rejected,
    /// HTTP 403/429 with no quota left; the payload is the backoff in seconds.
    #[error("rate limited")]
    RateLimited(Option<u64>),
    /// HTTP 403 for a missing permission.
    #[error("{0}")]
    Forbidden(String),
    /// Any other non-success status.
    #[error("GitHub returned HTTP {0}")]
    Status(u16),
    /// A GraphQL or API error message.
    #[error("{0}")]
    Message(String),
    /// Connection, TLS or HTTP transport failed.
    #[error("GitHub request failed")]
    Unreachable,
    /// The reply body was larger than allowed.
    #[error("GitHub reply was too large")]
    TooLarge,
    /// The reply was not valid JSON.
    #[error("GitHub reply was not valid JSON")]
    InvalidJson,
    /// The GraphQL reply had neither data nor a usable error.
    #[error("GitHub sent no data")]
    NoData,
    /// The configured URL or host was invalid.
    #[error("GitHub URL is invalid")]
    InvalidUrl,
    /// The secure connection failed.
    #[error("secure connection to GitHub failed")]
    Tls,
}

impl From<HttpError> for GithubError {
    fn from(error: HttpError) -> Self {
        match error {
            HttpError::Unreachable => Self::Unreachable,
            HttpError::TooLarge => Self::TooLarge,
            HttpError::InvalidUrl => Self::InvalidUrl,
            HttpError::Tls => Self::Tls,
        }
    }
}

impl GithubError {
    /// Short text for the topic `error` field; never includes the token.
    fn message(&self) -> String {
        self.to_string()
    }
}

// -------------------------------------------------------------------- GitHub

/// One pull request waiting for the user's review.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReviewRequest {
    /// Pull request title, clipped.
    pub title: String,
    /// Repository name without the owner.
    pub repo: String,
    /// Pull request number.
    pub number: u64,
    /// `pass`, `fail`, `pending` or `none`.
    pub ci: String,
}

/// One of the user's open pull requests.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MyPullRequest {
    /// Pull request title, clipped.
    pub title: String,
    /// Repository name without the owner.
    pub repo: String,
    /// Pull request number.
    pub number: u64,
    /// `approved`, `changes` or `pending`.
    pub review: String,
    /// `pass`, `fail`, `pending` or `none`.
    pub ci: String,
}

/// The GitHub half of the `work` topic.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GithubWork {
    /// Pull requests waiting for the user's review.
    pub review_requests: Vec<ReviewRequest>,
    /// The user's open pull requests.
    pub my_prs: Vec<MyPullRequest>,
}

/// One merged pull request on the `ship` topic.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ShippedPullRequest {
    /// Pull request title, clipped.
    pub title: String,
    /// Repository name without the owner.
    pub repo: String,
    /// Pull request number.
    pub number: u64,
    /// Merge time, Unix milliseconds.
    pub at: i64,
    /// `none`, `running`, `ok` or `failed`.
    pub deploy: String,
}

/// One failed Actions run on the `ship` topic.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FailedRun {
    /// Workflow name, clipped.
    pub name: String,
    /// Repository name without the owner.
    pub repo: String,
    /// Branch the run was for.
    pub branch: String,
    /// Start time, Unix milliseconds.
    pub at: i64,
}

/// Parsed GraphQL result plus the repositories to check for failed runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pulls {
    /// Review queue and my open pull requests.
    pub work: GithubWork,
    /// Merged pull requests from the last week, newest first.
    pub shipped: Vec<ShippedPullRequest>,
    /// `owner/name` repositories seen in the response, deduplicated.
    pub repos: Vec<String>,
}

/// Topic payloads built from one fetch.
pub struct Summary {
    /// Value for the `ship` topic.
    pub ship: Value,
    /// Value for the `work` topic.
    pub work: Value,
}

#[derive(Serialize)]
struct ShipValue<'a> {
    shipped: &'a [ShippedPullRequest],
    failed: &'a [FailedRun],
    error: Option<&'a str>,
}

#[derive(Serialize)]
struct WorkValue<'a> {
    sessions: Vec<Value>,
    github: WorkGithubValue<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkGithubValue<'a> {
    review_requests: &'a [ReviewRequest],
    my_prs: &'a [MyPullRequest],
    error: Option<&'a str>,
}

/// Builds both topic values. Failed runs are newest first.
pub fn summarize(pulls: &Pulls, failed: &[FailedRun], error: Option<&str>) -> Summary {
    let mut failed = failed.to_vec();
    failed.sort_by_key(|run| std::cmp::Reverse(run.at));
    let ship = serde_json::to_value(ShipValue {
        shipped: &pulls.shipped,
        failed: &failed,
        error,
    })
    .unwrap_or(Value::Null);
    let work = serde_json::to_value(WorkValue {
        sessions: Vec::new(),
        github: WorkGithubValue {
            review_requests: &pulls.work.review_requests,
            my_prs: &pulls.work.my_prs,
            error,
        },
    })
    .unwrap_or(Value::Null);
    Summary { ship, work }
}

/// Builds the GraphQL request body for `now_ms`.
pub fn github_query_body(now_ms: i64) -> String {
    let week_ago = now_ms.div_euclid(1000).saturating_sub(7 * 86_400);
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

/// Parses the GraphQL search response.
pub fn parse_pulls(value: &Value) -> Result<Pulls, GithubError> {
    let data = value.get("data").filter(|data| data.is_object());
    if let Some(first) = value
        .get("errors")
        .and_then(Value::as_array)
        .and_then(|errors| errors.first())
    {
        let kind = text_at(first, "/type");
        if kind == "FORBIDDEN" {
            return Err(GithubError::Forbidden(
                "token is missing permission: pull requests".to_owned(),
            ));
        }
        if kind == "RATE_LIMITED" {
            return Err(GithubError::RateLimited(None));
        }
        if data.is_none() {
            return Err(GithubError::Message(clip(
                &format!("GitHub: {}", text_at(first, "/message")),
                MAX_TEXT_CHARS,
            )));
        }
    }
    let Some(data) = data else {
        return Err(GithubError::NoData);
    };
    let mut repos: Vec<String> = Vec::new();
    let mut remember = |nwo: &str| {
        if valid_repo_path(nwo) && !repos.iter().any(|seen| seen == nwo) {
            repos.push(nwo.to_owned());
        }
    };
    let review_requests = nodes(data, "rr")
        .map(|node| ReviewRequest {
            title: clip(text_at(node, "/title"), MAX_TEXT_CHARS),
            repo: clip(text_at(node, "/repository/name"), MAX_REPO_CHARS),
            number: node.get("number").and_then(Value::as_u64).unwrap_or(0),
            ci: ci_state(&last_commit_state(node)).to_owned(),
        })
        .collect();
    let my_prs = nodes(data, "mine")
        .map(|node| {
            remember(text_at(node, "/repository/nameWithOwner"));
            MyPullRequest {
                title: clip(text_at(node, "/title"), MAX_TEXT_CHARS),
                repo: clip(text_at(node, "/repository/name"), MAX_REPO_CHARS),
                number: node.get("number").and_then(Value::as_u64).unwrap_or(0),
                review: review_state(text_at(node, "/reviewDecision")).to_owned(),
                ci: ci_state(&last_commit_state(node)).to_owned(),
            }
        })
        .collect();
    let mut shipped: Vec<ShippedPullRequest> = nodes(data, "merged")
        .filter_map(|node| {
            let at = parse_timestamp_ms(text_at(node, "/mergedAt"))?;
            remember(text_at(node, "/repository/nameWithOwner"));
            let deploy = deploy_state(&rollup_state(
                node.pointer("/mergeCommit/statusCheckRollup"),
            ));
            Some(ShippedPullRequest {
                title: clip(text_at(node, "/title"), MAX_TEXT_CHARS),
                repo: clip(text_at(node, "/repository/name"), MAX_REPO_CHARS),
                number: node.get("number").and_then(Value::as_u64).unwrap_or(0),
                at,
                deploy: deploy.to_owned(),
            })
        })
        .collect();
    shipped.sort_by_key(|pull| std::cmp::Reverse(pull.at));
    Ok(Pulls {
        work: GithubWork {
            review_requests,
            my_prs,
        },
        shipped,
        repos,
    })
}

/// Parses one `/actions/runs` page into failed runs.
pub fn parse_failed_runs(value: &Value, repo_name: &str) -> Vec<FailedRun> {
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
            let at = parse_timestamp_ms(text_at(run, "/run_started_at"))
                .or_else(|| parse_timestamp_ms(text_at(run, "/created_at")))?;
            Some(FailedRun {
                name: clip(text_at(run, "/name"), MAX_TEXT_CHARS),
                repo: clip(repo_name, MAX_REPO_CHARS),
                branch: clip(text_at(run, "/head_branch"), MAX_REPO_CHARS),
                at,
            })
        })
        .collect()
}

fn nodes<'a>(data: &'a Value, alias: &str) -> impl Iterator<Item = &'a Value> {
    data.pointer(&format!("/{alias}/nodes"))
        .and_then(Value::as_array)
        .map(|nodes| nodes.as_slice())
        .unwrap_or(&[])
        .iter()
        .filter(|node| node.get("number").and_then(Value::as_u64).is_some())
}

fn text_at<'a>(value: &'a Value, pointer: &str) -> &'a str {
    value.pointer(pointer).and_then(Value::as_str).unwrap_or("")
}

fn rollup_state(rollup: Option<&Value>) -> String {
    rollup
        .and_then(|rollup| rollup.get("state"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

fn last_commit_state(node: &Value) -> String {
    rollup_state(
        node.pointer("/commits/nodes")
            .and_then(Value::as_array)
            .and_then(|list| list.last())
            .and_then(|last| last.pointer("/commit/statusCheckRollup")),
    )
}

fn ci_state(state: &str) -> &'static str {
    match state {
        "SUCCESS" => "pass",
        "FAILURE" | "ERROR" => "fail",
        "PENDING" | "EXPECTED" => "pending",
        _ => "none",
    }
}

fn deploy_state(state: &str) -> &'static str {
    match state {
        "SUCCESS" => "ok",
        "FAILURE" | "ERROR" | "TIMED_OUT" | "STARTUP_FAILURE" | "CANCELLED" => "failed",
        "PENDING" | "EXPECTED" | "IN_PROGRESS" | "QUEUED" | "WAITING" => "running",
        _ => "none",
    }
}

fn review_state(decision: &str) -> &'static str {
    match decision {
        "APPROVED" => "approved",
        "CHANGES_REQUESTED" => "changes",
        _ => "pending",
    }
}

fn short_repo(nwo: &str) -> &str {
    nwo.rsplit_once('/').map_or(nwo, |(_, name)| name)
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

// ---------------------------------------------------------------------- time

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0)
}

/// `YYYY-MM-DD` for a Unix second count.
fn date_only(epoch_secs: i64) -> String {
    let (year, month, day) = civil_from_days(epoch_secs.div_euclid(86_400));
    format!("{year:04}-{month:02}-{day:02}")
}

/// `YYYY-MM-DDTHH:MM:SSZ` for a Unix second count.
fn iso8601_seconds(epoch_secs: i64) -> String {
    let days = epoch_secs.div_euclid(86_400);
    let rest = epoch_secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = rest / 3600;
    let minute = rest % 3600 / 60;
    let second = rest % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Parses an RFC 3339 instant such as `2026-12-19T10:00:00Z` to Unix milliseconds.
pub(super) fn parse_timestamp_ms(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.len() < 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let part = |from: usize, to: usize| text.get(from..to)?.parse::<i64>().ok();
    let year = part(0, 4)?;
    let month = part(5, 7)?;
    let day = part(8, 10)?;
    let hour = part(11, 13)?;
    let minute = part(14, 16)?;
    let second = part(17, 19)?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=60).contains(&second)
    {
        return None;
    }
    let mut rest = text.get(19..)?;
    let mut millis = 0i64;
    if let Some(fraction) = rest.strip_prefix('.') {
        let digits: String = fraction
            .chars()
            .take_while(|ch| ch.is_ascii_digit())
            .collect();
        if digits.is_empty() {
            return None;
        }
        let count = digits.len();
        let mut padded = digits;
        padded.truncate(3);
        while padded.len() < 3 {
            padded.push('0');
        }
        millis = padded.parse().ok()?;
        rest = fraction.get(count..)?;
    }
    let offset = match rest {
        "Z" | "" => 0,
        other => {
            let sign = match other.as_bytes().first()? {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let (hours, minutes) = other.get(1..)?.split_once(':')?;
            let hours: i64 = hours.parse().ok()?;
            let minutes: i64 = minutes.parse().ok()?;
            sign * (hours * 3600 + minutes * 60)
        }
    };
    let days = days_from_civil(year, month as u32, day as u32);
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second - offset;
    Some(seconds * 1000 + millis)
}

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = (i64::from(month) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Civil date for days since 1970-01-01 (Howard Hinnant's algorithm).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (
        if month <= 2 { year + 1 } else { year },
        month as u32,
        day as u32,
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use serde_json::json;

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
    fn parses_pulls_and_repos() {
        let pulls = parse_pulls(&serde_json::from_str(GH_BODY).unwrap()).unwrap();
        assert_eq!(pulls.work.review_requests.len(), 1);
        assert_eq!(pulls.work.review_requests[0].repo, "phonebox");
        assert_eq!(pulls.work.review_requests[0].ci, "pass");
        assert_eq!(pulls.work.my_prs[0].review, "approved");
        assert_eq!(pulls.work.my_prs[0].ci, "none");
        assert_eq!(pulls.shipped.len(), 2);
        assert_eq!(pulls.shipped[0].title, "New");
        assert_eq!(pulls.shipped[0].deploy, "none");
        assert_eq!(pulls.shipped[1].deploy, "failed");
        assert_eq!(
            pulls.repos,
            vec!["me/glance".to_owned(), "me/site".to_owned()]
        );
    }

    #[test]
    fn graphql_errors_are_mapped() {
        let forbidden = json!({"data":null,"errors":[{"type":"FORBIDDEN","message":"Resource not accessible by personal access token"}]});
        assert_eq!(
            parse_pulls(&forbidden).unwrap_err(),
            GithubError::Forbidden("token is missing permission: pull requests".to_owned())
        );
        let limited =
            json!({"errors":[{"type":"RATE_LIMITED","message":"API rate limit exceeded"}]});
        assert_eq!(
            parse_pulls(&limited).unwrap_err(),
            GithubError::RateLimited(None)
        );
        let other = json!({"errors":[{"message":"bad"}]});
        assert!(matches!(parse_pulls(&other), Err(GithubError::Message(_))));
        assert_eq!(parse_pulls(&json!({})).unwrap_err(), GithubError::NoData);
    }

    #[test]
    fn failed_runs_are_parsed_and_filtered() {
        let value = json!({"workflow_runs":[
            {"name":"CI","head_branch":"main","conclusion":"failure","run_started_at":"2026-12-19T09:00:00Z"},
            {"name":"Lint","head_branch":"dev","conclusion":"success","run_started_at":"2026-12-19T09:00:00Z"},
            {"name":"Odd","conclusion":"failure","run_started_at":"bad"}]});
        let runs = parse_failed_runs(&value, "glance");
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].name, "CI");
        assert_eq!(runs[0].repo, "glance");
        assert_eq!(
            runs[0].at,
            parse_timestamp_ms("2026-12-19T09:00:00Z").unwrap()
        );
        assert!(parse_failed_runs(&json!({}), "x").is_empty());
    }

    #[test]
    fn summarize_builds_both_topics() {
        let pulls = parse_pulls(&serde_json::from_str(GH_BODY).unwrap()).unwrap();
        let runs = json!({"workflow_runs":[
            {"name":"CI","head_branch":"main","conclusion":"failure","run_started_at":"2026-12-19T09:00:00Z"}]});
        let failed = parse_failed_runs(&runs, "glance");
        let summary = summarize(&pulls, &failed, None);
        let new_at = parse_timestamp_ms("2026-12-19T10:00:00Z").unwrap();
        let old_at = parse_timestamp_ms("2026-12-17T10:00:00Z").unwrap();
        let run_at = parse_timestamp_ms("2026-12-19T09:00:00Z").unwrap();
        assert_eq!(
            summary.ship,
            json!({
                "shipped": [
                    {"title":"New","repo":"site","number":2,"at":new_at,"deploy":"none"},
                    {"title":"Old","repo":"glance","number":1,"at":old_at,"deploy":"failed"},
                ],
                "failed": [{"name":"CI","repo":"glance","branch":"main","at":run_at}],
                "error": null,
            })
        );
        assert_eq!(
            summary.work,
            json!({
                "sessions": [],
                "github": {
                    "reviewRequests": [
                        {"title":"Add swipe","repo":"phonebox","number":214,"ci":"pass"}
                    ],
                    "myPrs": [
                        {"title":"Cache weather","repo":"glance","number":134,"review":"approved","ci":"none"}
                    ],
                    "error": null,
                },
            })
        );
    }

    #[test]
    fn summarize_reports_errors_with_empty_data() {
        let summary = summarize(&Pulls::default(), &[], Some("token rejected"));
        assert_eq!(summary.ship["shipped"], json!([]));
        assert_eq!(summary.ship["error"], "token rejected");
        assert_eq!(summary.work["sessions"], json!([]));
        assert_eq!(summary.work["github"]["reviewRequests"], json!([]));
        assert_eq!(summary.work["github"]["error"], "token rejected");
    }

    #[test]
    fn timestamps_parse_and_format() {
        assert_eq!(parse_timestamp_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_timestamp_ms("2000-01-01T00:00:00Z"),
            Some(946_684_800_000)
        );
        assert_eq!(
            parse_timestamp_ms("2026-12-19T10:00:00.250Z"),
            parse_timestamp_ms("2026-12-19T10:00:00Z").map(|value| value + 250)
        );
        assert_eq!(
            parse_timestamp_ms("2026-12-19T10:00:00+02:00"),
            parse_timestamp_ms("2026-12-19T08:00:00Z")
        );
        assert_eq!(parse_timestamp_ms("nope"), None);
        assert_eq!(parse_timestamp_ms("2026-13-19T10:00:00Z"), None);
        assert_eq!(date_only(0), "1970-01-01");
        assert_eq!(iso8601_seconds(0), "1970-01-01T00:00:00Z");
        let seconds = parse_timestamp_ms("2026-12-19T10:00:00Z").unwrap() / 1000;
        assert_eq!(iso8601_seconds(seconds), "2026-12-19T10:00:00Z");
        assert_eq!(date_only(seconds), "2026-12-19");
    }

    #[test]
    fn query_body_uses_the_phone_queries() {
        let body = github_query_body(parse_timestamp_ms("2026-12-19T12:00:00Z").unwrap());
        assert!(body.contains("merged:>=2026-12-12"));
        assert!(body.contains("review-requested:@me"));
        assert!(body.contains("author:@me"));
        assert!(body.contains("statusCheckRollup"));
    }

    #[test]
    fn status_mapping() {
        assert_eq!(ci_state("SUCCESS"), "pass");
        assert_eq!(ci_state("FAILURE"), "fail");
        assert_eq!(ci_state("PENDING"), "pending");
        assert_eq!(ci_state(""), "none");
        assert_eq!(deploy_state("SUCCESS"), "ok");
        assert_eq!(deploy_state("FAILURE"), "failed");
        assert_eq!(deploy_state("IN_PROGRESS"), "running");
        assert_eq!(deploy_state(""), "none");
        assert_eq!(review_state("APPROVED"), "approved");
        assert_eq!(review_state("CHANGES_REQUESTED"), "changes");
        assert_eq!(review_state("REVIEW_REQUIRED"), "pending");
    }

    #[test]
    fn response_status_mapping() {
        let reply = |status: u16, headers: HeaderMap| Reply {
            status,
            headers,
            body: Vec::new(),
        };
        let rejected = check(&reply(401, HeaderMap::new())).unwrap_err();
        assert_eq!(rejected, GithubError::Rejected);
        assert_eq!(rejected.message(), "token rejected");
        assert_eq!(
            check(&reply(500, HeaderMap::new())).unwrap_err(),
            GithubError::Status(500)
        );
        assert_eq!(
            check(&reply(403, HeaderMap::new())).unwrap_err(),
            GithubError::Forbidden("token is missing permission".to_owned())
        );
        let mut headers = HeaderMap::new();
        headers.insert("x-ratelimit-remaining", "0".parse().unwrap());
        headers.insert("x-ratelimit-reset", "1".parse().unwrap());
        assert!(matches!(
            check(&reply(403, headers)).unwrap_err(),
            GithubError::RateLimited(Some(60))
        ));
        assert!(matches!(
            check(&reply(429, HeaderMap::new())).unwrap_err(),
            GithubError::RateLimited(None)
        ));
    }

    #[test]
    fn retry_after_uses_headers_with_bounds() {
        let mut headers = HeaderMap::new();
        headers.insert("retry-after", "120".parse().unwrap());
        assert_eq!(retry_after(&headers, 1_000), Some(120));
        headers.clear();
        headers.insert("retry-after", "1".parse().unwrap());
        assert_eq!(retry_after(&headers, 1_000), Some(60));
        headers.clear();
        headers.insert("x-ratelimit-reset", "1500".parse().unwrap());
        assert_eq!(retry_after(&headers, 1_000), Some(500));
        assert_eq!(retry_after(&headers, 2_000), Some(60));
        assert_eq!(retry_after(&HeaderMap::new(), 0), None);
    }

    #[test]
    fn repo_paths_are_checked() {
        assert!(valid_repo_path("me/glance.rs"));
        assert!(!valid_repo_path("me/.."));
        assert!(!valid_repo_path("me"));
        assert!(!valid_repo_path("a/b?c"));
        assert!(!valid_repo_path("a/b/c"));
        assert_eq!(short_repo("me/glance"), "glance");
        assert_eq!(short_repo("glance"), "glance");
    }

    #[test]
    fn text_is_clipped_and_cleaned() {
        assert_eq!(clip("  hi\tthere  ", 20), "hi there");
        let long = "a".repeat(200);
        let clipped = clip(&long, MAX_TEXT_CHARS);
        assert_eq!(clipped.chars().count(), MAX_TEXT_CHARS);
        assert!(clipped.ends_with('\u{2026}'));
        assert_eq!(clip("éé", 1), "\u{2026}");
        assert_eq!(clip("short", 5), "short");
    }

    fn temp_file(name: &str) -> PathBuf {
        let mut random = [0u8; 8];
        getrandom::fill(&mut random).unwrap();
        let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        std::env::temp_dir().join(format!(
            "glance-github-{}-{suffix}-{name}",
            std::process::id()
        ))
    }

    #[test]
    fn module_constructor_reads_token_and_checks_repos() {
        let file = temp_file("token");
        std::fs::write(&file, "  ghp_secret \n").unwrap();
        let module = GithubModule::new(GithubConfig {
            token_file: Some(file.clone()),
            repos: vec![
                " me/glance ".to_string(),
                "me/glance".to_string(),
                "o/r".to_string(),
            ],
        })
        .unwrap();
        assert!(
            matches!(&module.client.token, TokenSource::File(token) if token.as_str() == "ghp_secret")
        );
        assert_eq!(
            module.client.repos,
            vec!["me/glance".to_string(), "o/r".to_string()]
        );
        let info = module.info();
        assert_eq!(info.id.as_str(), "github");
        assert_eq!(info.topics.len(), 2);
        assert_eq!(info.topics[0].as_str(), "ship");
        assert_eq!(info.topics[1].as_str(), "work");
        assert!(info.actions.is_empty());
        assert_eq!(module.action_permission(), ActionPermission::Actions);

        assert!(
            GithubModule::new(GithubConfig {
                token_file: Some(file.clone()),
                repos: vec!["not a repo".to_string()],
            })
            .is_err()
        );
        std::fs::write(&file, " \n\t ").unwrap();
        assert!(
            GithubModule::new(GithubConfig {
                token_file: Some(file.clone()),
                repos: Vec::new(),
            })
            .is_err()
        );
        std::fs::remove_file(&file).unwrap();
        assert!(
            GithubModule::new(GithubConfig {
                token_file: Some(file),
                repos: Vec::new(),
            })
            .is_err()
        );
    }

    #[tokio::test]
    async fn a_cli_that_gives_no_token_reads_as_signed_out() {
        // This test program knows no `auth` argument and fails, like `gh` without a login.
        let program = std::env::current_exe().unwrap();
        let error = cli_token(&program).await.unwrap_err();
        assert_eq!(error, GithubError::SignedOut);
        assert!(error.message().contains("gh auth login"));
        let missing = temp_file("no-gh");
        assert!(cli_token(&missing).await.is_err());
    }

    /// Uses this computer's `gh` login: `cargo test … real_login -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "asks GitHub with this computer's login"]
    async fn real_login() {
        let module = GithubModule::new(GithubConfig {
            token_file: None,
            repos: Vec::new(),
        })
        .unwrap();
        let fetched = module.client.fetch(now_ms()).await.unwrap();
        println!(
            "{} merged, {} open, {} to review, {} failed runs, error {:?}",
            fetched.pulls.shipped.len(),
            fetched.pulls.work.my_prs.len(),
            fetched.pulls.work.review_requests.len(),
            fetched.failed.len(),
            fetched.error
        );
    }

    #[test]
    fn publish_only_sends_wanted_topics() {
        let file = temp_file("publish-token");
        std::fs::write(&file, "token").unwrap();
        let module = GithubModule::new(GithubConfig {
            token_file: Some(file.clone()),
            repos: Vec::new(),
        })
        .unwrap();
        let (hub, mut runtimes) = crate::module::Hub::new(vec![Box::new(module)]).unwrap();
        let (_module, ctx) = runtimes.pop().unwrap();
        let ship = Topic::parse("ship").unwrap();
        let work = Topic::parse("work").unwrap();
        let summary = summarize(&Pulls::default(), &[], Some("boom"));

        let (id, _) = hub.register_subscriber(std::slice::from_ref(&ship));
        publish(&ctx, &ship, &work, &summary);
        let mut sent = std::collections::HashMap::new();
        let updates = hub.pending_updates(
            &[ship.clone(), work.clone()],
            &mut sent,
            true,
            tokio::time::Instant::now(),
        );
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].topic, ship);
        assert_eq!(updates[0].value["error"], "boom");
        hub.remove_subscriber(id);

        let (id, _) = hub.register_subscriber(std::slice::from_ref(&work));
        publish(&ctx, &ship, &work, &summary);
        let updates = hub.pending_updates(
            std::slice::from_ref(&work),
            &mut std::collections::HashMap::new(),
            true,
            tokio::time::Instant::now(),
        );
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].topic, Topic::parse("work").unwrap());
        hub.remove_subscriber(id);
        std::fs::remove_file(&file).unwrap();
    }

    #[test]
    fn pulls_without_numbers_and_partial_errors() {
        let value = json!({"data": {
            "rr": {"nodes": [
                {"number": 2, "reviewDecision": "CHANGES_REQUESTED",
                 "commits": {"nodes": [{"commit": {"statusCheckRollup": {"state": "FAILURE"}}}]}},
                {"title": "no number"}
            ]},
            "mine": {"nodes": [{"number": 3, "repository": {"nameWithOwner": "bad repo"}}]},
            "merged": {"nodes": [
                {"number": 4, "mergedAt": "2026-12-19T10:00:00+02:00",
                 "repository": {"nameWithOwner": "me/x", "name": "x"}}
            ]}
        }, "errors": [{"message": "partial failure"}]});
        let pulls = parse_pulls(&value).unwrap();
        assert_eq!(pulls.work.review_requests.len(), 1);
        assert_eq!(pulls.work.review_requests[0].ci, "fail");
        assert_eq!(pulls.work.review_requests[0].title, "");
        assert_eq!(pulls.work.my_prs[0].review, "pending");
        assert_eq!(pulls.repos, vec!["me/x".to_string()]);
        assert_eq!(pulls.shipped.len(), 1);
        assert_eq!(
            pulls.shipped[0].at,
            parse_timestamp_ms("2026-12-19T08:00:00Z").unwrap()
        );

        let forbidden_with_data = json!({
            "data": {"rr": {"nodes": []}},
            "errors": [{"type": "FORBIDDEN", "message": "no"}]
        });
        assert!(matches!(
            parse_pulls(&forbidden_with_data),
            Err(GithubError::Forbidden(_))
        ));
        let no_error_shape = json!({"data": {"rr": {"nodes": []}}, "errors": "text"});
        assert!(parse_pulls(&no_error_shape).is_ok());
    }

    #[test]
    fn failed_runs_use_created_at_as_fallback() {
        let value = json!({"workflow_runs": [
            {"name": "Timeout", "head_branch": "main", "conclusion": "timed_out",
             "created_at": "2026-12-19T09:00:00Z"},
            {"name": "Startup", "conclusion": "startup_failure",
             "run_started_at": "2026-12-19T08:00:00Z"},
            {"name": "Cancelled", "conclusion": "cancelled",
             "run_started_at": "2026-12-19T09:00:00Z"},
            {"name": "No date", "conclusion": "failure"}
        ]});
        let runs = parse_failed_runs(&value, "o/r");
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].name, "Timeout");
        assert_eq!(
            runs[0].at,
            parse_timestamp_ms("2026-12-19T09:00:00Z").unwrap()
        );
        assert_eq!(runs[1].name, "Startup");
    }

    #[test]
    fn timestamps_handle_offsets_fractions_and_bad_text() {
        let utc = parse_timestamp_ms("2026-12-19T10:00:00Z").unwrap();
        assert_eq!(parse_timestamp_ms("2026-12-19T10:00:00"), None);
        assert_eq!(
            parse_timestamp_ms("2026-12-19T10:00:00.123456Z"),
            Some(utc + 123)
        );
        assert_eq!(parse_timestamp_ms("2026-12-19T10:00:00.Z"), None);
        assert_eq!(parse_timestamp_ms("2026-12-19T10:00:00X"), None);
        assert_eq!(parse_timestamp_ms("2026-12-19T10:00:00+02"), None);
        assert_eq!(parse_timestamp_ms("2026-12-19T10:00:00+aa:00"), None);
        assert_eq!(
            parse_timestamp_ms("2026-12-19T10:00:00-02:30"),
            Some(utc + 9_000_000)
        );
        assert_eq!(parse_timestamp_ms("2026-12-19 10:00:00Z"), None);
        assert_eq!(
            parse_timestamp_ms("2026-12-19T10:00:60Z"),
            Some(utc + 60_000)
        );
        assert_eq!(parse_timestamp_ms("2026-12-19T10:00:61Z"), None);
        assert_eq!(parse_timestamp_ms("2026-12-19T10:00"), None);
        assert_eq!(parse_timestamp_ms(""), None);
    }

    #[test]
    fn civil_dates_round_trip_before_and_after_1970() {
        for days in [-800_000i64, -1, 0, 1, 19_000, 800_000] {
            let (year, month, day) = civil_from_days(days);
            assert_eq!(days_from_civil(year, month, day), days);
        }
        assert_eq!(date_only(-86_400), "1969-12-31");
        assert_eq!(iso8601_seconds(-1), "1969-12-31T23:59:59Z");
    }

    #[test]
    fn retry_after_falls_back_to_rate_limit_reset() {
        let mut headers = HeaderMap::new();
        headers.insert("retry-after", "abc".parse().unwrap());
        headers.insert("x-ratelimit-reset", "1100".parse().unwrap());
        assert_eq!(retry_after(&headers, 1000), Some(100));
        headers.insert("x-ratelimit-reset", "not-a-number".parse().unwrap());
        assert_eq!(retry_after(&headers, 1000), None);
    }

    #[test]
    fn every_error_has_a_short_message() {
        let errors = [
            GithubError::Rejected,
            GithubError::RateLimited(Some(60)),
            GithubError::Forbidden("missing".to_string()),
            GithubError::Status(500),
            GithubError::Message("bad".to_string()),
            GithubError::Unreachable,
            GithubError::TooLarge,
            GithubError::InvalidJson,
            GithubError::NoData,
            GithubError::InvalidUrl,
            GithubError::Tls,
        ];
        for error in errors {
            assert!(!error.message().is_empty());
        }
    }
}
