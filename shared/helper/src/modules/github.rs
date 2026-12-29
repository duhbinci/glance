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
//! The token is read once from `token_file` at startup and never logged. The
//! queries are the ones the phone uses when it talks to GitHub directly: one
//! GraphQL search for review requests, my open pull requests and merged pull
//! requests, then the Actions runs endpoint per repository for failed runs.
//!
//! `rustls` is built without bundled roots in this crate, so the trust anchors
//! come from [`ca_bundle_paths`]: `SSL_CERT_FILE` / `CURL_CA_BUNDLE`, then the
//! platform PEM bundle. When no bundle can be read the module reports a TLS
//! error instead of connecting insecurely.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use glance_protocol::{Ident, Module as ModuleInfo, Topic};
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::{HeaderMap, Request};
use hyper_util::rt::TokioIo;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, RootCertStore};
use serde::Serialize;
use serde_json::Value;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use zeroize::{Zeroize, Zeroizing};

use crate::module::{ActionPermission, BoxFuture, Module, ModuleContext};

const GITHUB_TOPICS: [&str; 2] = ["ship", "work"];
/// Gap between two fetches while a phone subscribes.
const POLL_INTERVAL: Duration = Duration::from_secs(120);
/// How long the phone keeps a published value.
const TOPIC_TTL: Duration = Duration::from_secs(600);
/// Whole request limit, covering connect, TLS and the body.
const HTTP_TIMEOUT: Duration = Duration::from_secs(20);
/// Largest response body accepted from GitHub.
const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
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
    /// File holding the GitHub token. Read once at startup; never logged.
    pub token_file: PathBuf,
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
    /// Creates the module, reading the token from `config.token_file`.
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
        let token = read_token(&config.token_file)?;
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
            client: GithubClient {
                token: Arc::new(token),
                repos,
            },
        })
    }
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
    token: Arc<Zeroizing<String>>,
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
        match tokio::time::timeout(HTTP_TIMEOUT, self.send_inner(method, url, accept, body)).await {
            Ok(result) => result,
            Err(_) => Err(GithubError::Unreachable),
        }
    }

    async fn send_inner(
        &self,
        method: &str,
        url: &str,
        accept: &str,
        body: Option<Vec<u8>>,
    ) -> Result<Reply, GithubError> {
        let uri: hyper::Uri = url.parse().map_err(|_| GithubError::InvalidUrl)?;
        if uri.scheme_str() != Some("https") {
            return Err(GithubError::InvalidUrl);
        }
        let authority = uri.authority().ok_or(GithubError::InvalidUrl)?;
        let host = authority.host();
        let port = authority.port_u16().unwrap_or(443);
        let host_header = authority.as_str().to_owned();
        let connect_host = host.trim_start_matches('[').trim_end_matches(']');

        let tcp = TcpStream::connect((connect_host, port))
            .await
            .map_err(|_| GithubError::Unreachable)?;
        let server_name =
            ServerName::try_from(connect_host.to_owned()).map_err(|_| GithubError::InvalidUrl)?;
        let connector = TlsConnector::from(tls_config()?);
        let tls = connector
            .connect(server_name, tcp)
            .await
            .map_err(|_| GithubError::Tls)?;
        let io = TokioIo::new(tls);
        let (mut sender, connection) = hyper::client::conn::http1::handshake(io)
            .await
            .map_err(|_| GithubError::Unreachable)?;
        let task = tokio::spawn(async move {
            let _ = connection.await;
        });
        let result = async {
            let path = uri
                .path_and_query()
                .map(|value| value.as_str())
                .unwrap_or("/");
            let payload = body.map_or_else(Bytes::new, Bytes::from);
            let mut builder = Request::builder()
                .method(method)
                .uri(path)
                .header("Host", host_header)
                .header("User-Agent", "Glance-Helper")
                .header("Accept", accept)
                .header("X-GitHub-Api-Version", "2022-11-28")
                .header("Authorization", format!("Bearer {}", self.token.as_str()));
            if !payload.is_empty() {
                builder = builder.header("Content-Type", "application/json");
            }
            let request = builder
                .body(Full::new(payload))
                .map_err(|_| GithubError::InvalidUrl)?;
            let response = sender
                .send_request(request)
                .await
                .map_err(|_| GithubError::Unreachable)?;
            let status = response.status().as_u16();
            let headers = response.headers().clone();
            if let Some(length) = header(&headers, "content-length")
                .and_then(|text| text.trim().parse::<usize>().ok())
                && length > MAX_BODY_BYTES
            {
                return Err(GithubError::TooLarge);
            }
            let mut incoming = response.into_body();
            let mut bytes = Vec::new();
            while let Some(frame) = incoming.frame().await {
                let frame = frame.map_err(|_| GithubError::Unreachable)?;
                if let Some(data) = frame.data_ref() {
                    if bytes.len().saturating_add(data.len()) > MAX_BODY_BYTES {
                        return Err(GithubError::TooLarge);
                    }
                    bytes.extend_from_slice(data);
                }
            }
            Ok(Reply {
                status,
                headers,
                body: bytes,
            })
        }
        .await;
        task.abort();
        result
    }
}

struct Reply {
    status: u16,
    headers: HeaderMap,
    body: Vec<u8>,
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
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
    /// No trusted TLS roots are available on this machine.
    #[error("no trusted TLS roots available")]
    Tls,
}

impl GithubError {
    /// Short text for the topic `error` field; never includes the token.
    fn message(&self) -> String {
        self.to_string()
    }
}

// ----------------------------------------------------------------------- TLS

fn tls_config() -> Result<Arc<ClientConfig>, GithubError> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    if let Some(config) = CONFIG.get() {
        return Ok(Arc::clone(config));
    }
    let config = build_tls_config()?;
    // Cache only a successful build: a transient CA bundle failure must not stick for the
    // process lifetime. A concurrent first call may also win the set; both results are valid.
    let _ = CONFIG.set(Arc::clone(&config));
    Ok(config)
}

#[allow(deprecated)] // The ring provider is the only crypto backend enabled in this workspace.
fn build_tls_config() -> Result<Arc<ClientConfig>, GithubError> {
    let roots = root_store()?;
    let config =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|_| GithubError::Tls)?
            .with_root_certificates(roots)
            .with_no_client_auth();
    Ok(Arc::new(config))
}

fn root_store() -> Result<RootCertStore, GithubError> {
    let mut roots = RootCertStore::empty();
    for path in ca_bundle_paths() {
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        for der in pem_certificates(&text) {
            let _ = roots.add(der);
        }
    }
    if roots.is_empty() {
        Err(GithubError::Tls)
    } else {
        Ok(roots)
    }
}

/// PEM bundles tried in order. Environment variables come first so a machine
/// without a system bundle can point at one.
fn ca_bundle_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for key in ["SSL_CERT_FILE", "CURL_CA_BUNDLE"] {
        if let Some(value) = std::env::var_os(key) {
            paths.push(PathBuf::from(value));
        }
    }
    #[cfg(target_os = "linux")]
    {
        for path in [
            "/etc/ssl/certs/ca-certificates.crt",
            "/etc/pki/tls/certs/ca-bundle.crt",
            "/etc/ssl/cert.pem",
        ] {
            paths.push(PathBuf::from(path));
        }
    }
    #[cfg(target_os = "macos")]
    {
        paths.push(PathBuf::from("/etc/ssl/cert.pem"));
    }
    #[cfg(windows)]
    {
        for key in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(dir) = std::env::var_os(key) {
                let dir = PathBuf::from(dir);
                paths.push(dir.join("Git/mingw64/etc/ssl/certs/ca-bundle.crt"));
                paths.push(dir.join("Git/usr/ssl/certs/ca-bundle.crt"));
            }
        }
    }
    paths
}

/// Certificate blocks from a PEM bundle, decoded to DER.
fn pem_certificates(text: &str) -> Vec<CertificateDer<'static>> {
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    const END: &str = "-----END CERTIFICATE-----";
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find(BEGIN) {
        let after = &rest[start + BEGIN.len()..];
        let Some(end) = after.find(END) else {
            break;
        };
        if let Some(der) = base64_decode(&after[..end])
            && !der.is_empty()
        {
            out.push(CertificateDer::from(der));
        }
        rest = &after[end + END.len()..];
    }
    out
}

/// Standard base64 with padding; whitespace is ignored.
fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b' ' | b'\t' | b'\r' | b'\n' => continue,
            _ => return None,
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    Some(out)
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
    fn base64_and_pem_decoding() {
        assert_eq!(base64_decode("aGVsbG8="), Some(b"hello".to_vec()));
        assert_eq!(base64_decode("aG Vs\nbG8="), Some(b"hello".to_vec()));
        assert_eq!(base64_decode("!!"), None);
        let pem = "-----BEGIN CERTIFICATE-----\naGVsbG8=\n-----END CERTIFICATE-----\n";
        let certs = pem_certificates(pem);
        assert_eq!(certs.len(), 1);
        assert_eq!(certs[0].as_ref(), b"hello");
        assert!(pem_certificates("nothing here").is_empty());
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
            token_file: file.clone(),
            repos: vec![
                " me/glance ".to_string(),
                "me/glance".to_string(),
                "o/r".to_string(),
            ],
        })
        .unwrap();
        assert_eq!(module.client.token.as_str(), "ghp_secret");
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
                token_file: file.clone(),
                repos: vec!["not a repo".to_string()],
            })
            .is_err()
        );
        std::fs::write(&file, " \n\t ").unwrap();
        assert!(
            GithubModule::new(GithubConfig {
                token_file: file.clone(),
                repos: Vec::new(),
            })
            .is_err()
        );
        std::fs::remove_file(&file).unwrap();
        assert!(
            GithubModule::new(GithubConfig {
                token_file: file,
                repos: Vec::new(),
            })
            .is_err()
        );
    }

    #[test]
    fn publish_only_sends_wanted_topics() {
        let file = temp_file("publish-token");
        std::fs::write(&file, "token").unwrap();
        let module = GithubModule::new(GithubConfig {
            token_file: file.clone(),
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
    fn base64_decoding_edge_cases() {
        assert_eq!(base64_decode(""), Some(Vec::new()));
        assert_eq!(base64_decode("aGVsbG8"), Some(b"hello".to_vec()));
        assert_eq!(base64_decode("aGVsbG8=extra"), Some(b"hello".to_vec()));
        assert_eq!(base64_decode("="), Some(Vec::new()));
        assert_eq!(base64_decode("a"), Some(Vec::new()));
        assert_eq!(base64_decode("é"), None);
    }

    #[test]
    fn header_values_must_be_utf8() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-bin",
            hyper::header::HeaderValue::from_bytes(b"\xff").unwrap(),
        );
        assert!(header(&headers, "x-bin").is_none());
        assert!(header(&headers, "missing").is_none());
        headers.insert("x-ok", "yes".parse().unwrap());
        assert_eq!(header(&headers, "x-ok"), Some("yes"));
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
