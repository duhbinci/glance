//! Views and empty states for the AI Usages and Ship pages.
//!
//! OpenCode Go usage and GitHub data come from [`crate::remote`] when the user
//! has saved a key in Settings; Claude and Codex usage, AI sessions and GitHub
//! work come from the helper. Sample builders are only for tests and previews.

use std::cell::RefCell;
use std::rc::Rc;

use glance_core::Timestamp;
use glance_core::clock::{ClockModel, ClockOptions};
use slint::{Color, ComponentHandle, ModelRc, SharedString, VecModel};

use crate::GlanceApp;
use crate::remote::{GoUsage, RemoteSnapshot, SourceState};
use crate::sample::HOME_ZONE;
use crate::ui::{
    ActivityBarView, ActivityModelView, ActivityView, InsightRowData, UsageColumnView,
    UsageMeterView, UsageTileView,
};
use crate::usage_focus::{
    ACTIVITY_DAYS, AiActivity, DayActivity, ProviderId, UsageFocus, UsageMeter, UsageProvider,
};

/// One active AI coding session.
#[derive(Clone, Debug, PartialEq)]
pub struct AiSession {
    /// Project or session title.
    pub title: String,
    /// Tool name such as `Claude`.
    pub tool: String,
    /// State: `busy`, `waiting`, `idle` and so on.
    pub status: String,
    /// When the state began.
    pub since: Option<Timestamp>,
}

/// A pull request waiting for the user's review.
#[derive(Clone, Debug, PartialEq)]
pub struct ReviewRequest {
    /// PR title.
    pub title: String,
    /// Repository name.
    pub repo: String,
    /// PR number.
    pub number: u64,
    /// Check state such as `SUCCESS` or `FAILURE`.
    pub ci: String,
}

/// One of the user's own pull requests.
#[derive(Clone, Debug, PartialEq)]
pub struct MyPullRequest {
    /// PR title.
    pub title: String,
    /// Repository name.
    pub repo: String,
    /// PR number.
    pub number: u64,
    /// Review state such as `APPROVED`.
    pub review: String,
    /// Check state such as `SUCCESS` or `FAILURE`.
    pub ci: String,
}

/// GitHub data for the Sessions page.
#[derive(Clone, Debug, PartialEq)]
pub struct GithubWork {
    /// PRs waiting for a review.
    pub review_requests: Vec<ReviewRequest>,
    /// The user's own recent PRs.
    pub my_prs: Vec<MyPullRequest>,
    /// Optional GitHub error to show when the lists are empty.
    pub error: Option<String>,
}

/// Data for the Sessions page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorkData {
    /// Active AI sessions.
    pub sessions: Vec<AiSession>,
    /// GitHub queue, if available.
    pub github: Option<GithubWork>,
}

/// A merged pull request and the deploy/CI run after it.
#[derive(Clone, Debug, PartialEq)]
pub struct ShippedPullRequest {
    /// PR title.
    pub title: String,
    /// Repository name.
    pub repo: String,
    /// PR number.
    pub number: u64,
    /// Merge instant.
    pub at: Timestamp,
    /// Deploy conclusion: `success`, `failure`, `timed_out`, `cancelled`, `running` or `none`.
    pub deploy: String,
}

/// A failed Actions run in the last 24 hours.
#[derive(Clone, Debug, PartialEq)]
pub struct FailedAction {
    /// Workflow name.
    pub name: String,
    /// Repository name.
    pub repo: String,
    /// Branch name.
    pub branch: String,
    /// Run start instant.
    pub at: Timestamp,
}

/// Data for the Ship page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShipData {
    /// Recently merged PRs.
    pub shipped: Vec<ShippedPullRequest>,
    /// Failed runs in the last 24 hours.
    pub failed: Vec<FailedAction>,
    /// Optional GitHub error to show when the lists are empty.
    pub error: Option<String>,
}

/// Slint-ready values for the Sessions page.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionsView {
    /// Number of busy AI sessions, or a dash before data arrives.
    pub working: SharedString,
    /// Number of review requests, or a dash before data arrives.
    pub reviews: SharedString,
    /// Session rows.
    pub sessions: Vec<InsightRowData>,
    /// GitHub rows.
    pub github: Vec<InsightRowData>,
    /// Prompt shown when there are no session rows.
    pub list_empty: SharedString,
    /// Prompt shown when there are no GitHub rows.
    pub github_empty: SharedString,
}

/// Slint-ready values for the Ship page.
#[derive(Clone, Debug, PartialEq)]
pub struct ShipView {
    /// PRs merged today.
    pub merged_today: SharedString,
    /// Failed runs in the last 24 hours.
    pub failed_runs: SharedString,
    /// Shipped rows.
    pub shipped: Vec<InsightRowData>,
    /// Failed action rows.
    pub failed: Vec<InsightRowData>,
    /// Prompt shown when nothing merged.
    pub shipped_empty: SharedString,
    /// Prompt shown when nothing failed.
    pub failed_empty: SharedString,
}

fn millis(instant: Timestamp) -> i64 {
    instant
        .as_second()
        .saturating_mul(1000)
        .saturating_add(i64::from(instant.subsec_nanosecond().max(0)) / 1_000_000)
}

fn offset(now: Timestamp, seconds: i64) -> Timestamp {
    Timestamp::from_second(now.as_second().saturating_add(seconds)).unwrap_or(now)
}
fn clock_model(instant: Timestamp) -> Option<ClockModel> {
    ClockModel::from_instant(
        instant,
        HOME_ZONE,
        ClockOptions {
            twelve_hour: true,
            nepali_digits: false,
        },
    )
    .ok()
}

fn age_text(elapsed_ms: i64) -> String {
    let minutes = ((elapsed_ms.max(0) as f64) / 60_000.0).round().max(1.0) as i64;
    if minutes < 60 {
        format!("{minutes} min")
    } else if minutes < 1440 {
        format!("{} h", minutes / 60)
    } else if minutes < 2880 {
        "1 day".to_owned()
    } else {
        format!("{} days", minutes / 1440)
    }
}

/// Compact age for the Claude header and hero line, where space is tight.
fn age_compact(elapsed_ms: i64) -> String {
    let minutes = ((elapsed_ms.max(0) as f64) / 60_000.0).round().max(1.0) as i64;
    if minutes < 60 {
        format!("{minutes}m")
    } else if minutes < 1440 {
        format!("{}h", minutes / 60)
    } else if minutes < 2880 {
        "1d".to_owned()
    } else {
        format!("{}d", minutes / 1440)
    }
}

fn span_text(duration_ms: i64) -> String {
    let minutes = ((duration_ms.max(0) as f64) / 60_000.0).round().max(1.0) as i64;
    let hours = minutes / 60;
    if hours >= 48 {
        format!("{} days", ((hours as f64) / 24.0).round() as i64)
    } else if hours >= 24 {
        if hours > 24 {
            format!("1 day {} h", hours - 24)
        } else {
            "1 day".to_owned()
        }
    } else if hours > 0 {
        let mins = minutes % 60;
        if mins == 0 {
            format!("{hours} h")
        } else {
            format!("{hours} h {mins} min")
        }
    } else {
        format!("{minutes} min")
    }
}

fn clock12(instant: Timestamp) -> (String, String) {
    match clock_model(instant) {
        Some(model) => {
            let weekday: String = model.weekday.chars().take(3).collect();
            let time = format!("{} {}", model.time, model.am_pm.to_uppercase());
            (weekday, time)
        }
        None => (String::new(), String::new()),
    }
}

fn short_reset(reset: Timestamp, now: Timestamp) -> String {
    let (weekday, time) = clock12(reset);
    let ahead = millis(reset).saturating_sub(millis(now));
    // A weekday alone would be ambiguous that far out.
    if ahead >= 7 * 86_400_000 {
        when_text(reset, now)
    } else if ahead > 86_400_000 {
        format!("{weekday} {time}")
    } else {
        time
    }
}

pub(crate) fn when_text(at: Timestamp, now: Timestamp) -> String {
    let diff = millis(at).saturating_sub(millis(now));
    if diff < 0 {
        format!("{} ago", age_text(-diff))
    } else if diff < 7 * 86_400_000 {
        let (weekday, time) = clock12(at);
        format!("{weekday} {time}")
    } else if let Some(model) = clock_model(at) {
        let month: String = model.month.chars().take(3).collect();
        let day = model.day.trim_start_matches('0');
        format!("{month} {day}")
    } else {
        String::new()
    }
}

fn today_key(instant: Timestamp) -> Option<(String, String, String)> {
    let model = clock_model(instant)?;
    // Rebuild with English digits already guaranteed by clock_model.
    Some((model.year, model.month, model.day))
}

fn capitalize_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn ci_kind(ci: &str) -> &'static str {
    match ci {
        "SUCCESS" => "ok",
        "FAILURE" | "ERROR" => "fail",
        "" => "none",
        _ => "run",
    }
}

/// Converts AI sessions and GitHub work into the Sessions page values.
pub fn build_sessions_view(data: Option<&WorkData>, now: Timestamp) -> SessionsView {
    let Some(data) = data else {
        return SessionsView {
            working: SharedString::from("\u{2013}"),
            reviews: SharedString::from("\u{2013}"),
            sessions: Vec::new(),
            github: Vec::new(),
            list_empty: SharedString::from("No AI sessions reported."),
            github_empty: SharedString::from("No GitHub data yet."),
        };
    };

    let working = data
        .sessions
        .iter()
        .filter(|session| session.status == "busy")
        .count();
    let reviews_text = match &data.github {
        Some(github) => github.review_requests.len().to_string(),
        None => "\u{2013}".to_owned(),
    };

    let sessions = data
        .sessions
        .iter()
        .take(4)
        .map(|session| {
            let status = if session.status == "waiting" {
                "needs you".to_owned()
            } else {
                session.status.clone()
            };
            let since = session
                .since
                .map(|at| age_text(millis(now).saturating_sub(millis(at))))
                .unwrap_or_default();
            let subtitle = [capitalize_first(&session.tool), status, since]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" \u{00b7} ");
            InsightRowData {
                dot: SharedString::from(session.status.as_str()),
                title: SharedString::from(session.title.as_str()),
                subtitle: SharedString::from(subtitle),
                source: SharedString::default(),
                moment: SharedString::default(),
            }
        })
        .collect();

    let mut github = Vec::new();
    let mut github_error: Option<String> = None;
    if let Some(data) = &data.github {
        github_error = data.error.clone();
        for request in data.review_requests.iter().take(2) {
            github.push(InsightRowData {
                dot: SharedString::from(ci_kind(&request.ci)),
                title: SharedString::from(request.title.as_str()),
                subtitle: SharedString::from(format!(
                    "Review \u{00b7} {} #{}",
                    request.repo, request.number
                )),
                source: SharedString::from(format!(
                    "{} #{}",
                    short_repo(&request.repo),
                    request.number
                )),
                moment: SharedString::from("Review"),
            });
        }
        for pull in data.my_prs.iter().take(2) {
            let kind = ci_kind(&pull.ci);
            let checks = match kind {
                "ok" => "checks passed",
                "fail" => "checks failed",
                "run" => "checks running",
                _ => "",
            };
            let tail = if checks.is_empty() {
                format!("{} #{}", short_repo(&pull.repo), pull.number)
            } else {
                checks.to_owned()
            };
            let prefix = if pull.review == "APPROVED" {
                "Approved"
            } else {
                "Yours"
            };
            github.push(InsightRowData {
                dot: SharedString::from(kind),
                title: SharedString::from(pull.title.as_str()),
                subtitle: SharedString::from(format!("{prefix} \u{00b7} {tail}")),
                source: SharedString::from(tail),
                moment: SharedString::from(prefix),
            });
        }
    }

    let github_empty = match github_error.filter(|_| github.is_empty()) {
        Some(error) => error,
        None if data.github.is_none() => "GitHub not connected.".to_owned(),
        None => "Nothing waiting on GitHub.".to_owned(),
    };

    SessionsView {
        working: SharedString::from(working.to_string()),
        reviews: SharedString::from(reviews_text),
        sessions,
        github,
        list_empty: SharedString::from("No AI sessions running."),
        github_empty: SharedString::from(github_empty),
    }
}

/// Sample AI sessions and GitHub review queue used by the view tests and the preview.
pub fn sample_work(now: Timestamp) -> WorkData {
    WorkData {
        sessions: vec![
            AiSession {
                title: "glance".to_owned(),
                tool: "claude".to_owned(),
                status: "busy".to_owned(),
                since: Some(offset(now, -4 * 60)),
            },
            AiSession {
                title: "phonebox-config".to_owned(),
                tool: "claude".to_owned(),
                status: "waiting".to_owned(),
                since: Some(offset(now, -12 * 60)),
            },
            AiSession {
                title: "nust-hostel".to_owned(),
                tool: "claude".to_owned(),
                status: "busy".to_owned(),
                since: Some(offset(now, -27 * 60)),
            },
            AiSession {
                title: "notes".to_owned(),
                tool: "claude".to_owned(),
                status: "idle".to_owned(),
                since: Some(offset(now, -65 * 60)),
            },
        ],
        github: Some(GithubWork {
            review_requests: vec![
                ReviewRequest {
                    title: "Add swipe-up home gesture".to_owned(),
                    repo: "phonebox-config".to_owned(),
                    number: 214,
                    ci: "SUCCESS".to_owned(),
                },
                ReviewRequest {
                    title: "Polish landscape weather icons".to_owned(),
                    repo: "phonebox-config".to_owned(),
                    number: 218,
                    ci: "PENDING".to_owned(),
                },
            ],
            my_prs: vec![
                MyPullRequest {
                    title: "Add Android calendar page".to_owned(),
                    repo: "glance".to_owned(),
                    number: 132,
                    review: "APPROVED".to_owned(),
                    ci: "SUCCESS".to_owned(),
                },
                MyPullRequest {
                    title: "Cache weather responses".to_owned(),
                    repo: "glance".to_owned(),
                    number: 134,
                    review: "OPEN".to_owned(),
                    ci: "FAILURE".to_owned(),
                },
            ],
            error: None,
        }),
    }
}

fn deploy_word(deploy: &str) -> &str {
    match deploy {
        "success" => "deployed",
        "failure" => "deploy failed",
        "timed_out" => "deploy timed out",
        "cancelled" => "deploy cancelled",
        "running" => "deploying",
        "none" => "merged",
        other => other,
    }
}

/// The parts that are known, with dots between them.
fn join_known(parts: &[&str]) -> SharedString {
    let known: Vec<&str> = parts
        .iter()
        .copied()
        .filter(|part| !part.is_empty())
        .collect();
    SharedString::from(known.join(" \u{00b7} "))
}

/// A repository name short enough to leave room for the number behind it.
fn short_repo(repo: &str) -> String {
    const LONGEST: usize = 18;
    if repo.chars().count() <= LONGEST {
        return repo.to_owned();
    }
    let start: String = repo.chars().take(LONGEST - 1).collect();
    format!("{}\u{2026}", start.trim_end_matches(['-', '_', '.']))
}

/// Percent without its sign. Only nothing reads 0 and only everything reads 100.
fn percent_text(pct: f64) -> String {
    if pct > 0.0 && pct < 1.0 {
        "<1".to_owned()
    } else if (99.0..100.0).contains(&pct) {
        "99".to_owned()
    } else {
        (pct.round() as i64).to_string()
    }
}

/// Converts merged PRs, deploys and failed runs into the Ship page values.
pub fn build_ship_view(data: Option<&ShipData>, now: Timestamp) -> ShipView {
    let Some(data) = data else {
        return ShipView {
            merged_today: SharedString::from("\u{2013}"),
            failed_runs: SharedString::from("\u{2013}"),
            shipped: Vec::new(),
            failed: Vec::new(),
            shipped_empty: SharedString::from("No GitHub data yet."),
            failed_empty: SharedString::from("No GitHub data yet."),
        };
    };

    let today = today_key(now);
    let merged_today = today.as_ref().map_or(0, |today| {
        data.shipped
            .iter()
            .filter(|pull| today_key(pull.at).as_ref() == Some(today))
            .count()
    });

    let shipped = data
        .shipped
        .iter()
        .take(4)
        .map(|pull| InsightRowData {
            dot: SharedString::from(pull.deploy.as_str()),
            title: SharedString::from(pull.title.as_str()),
            subtitle: join_known(&[
                &format!("{} #{}", pull.repo, pull.number),
                deploy_word(&pull.deploy),
                &when_text(pull.at, now),
            ]),
            source: SharedString::from(format!("{} #{}", short_repo(&pull.repo), pull.number)),
            moment: SharedString::from(when_text(pull.at, now)),
        })
        .collect();

    let failed = data
        .failed
        .iter()
        .take(4)
        .map(|run| InsightRowData {
            dot: SharedString::from("failure"),
            title: SharedString::from(run.name.as_str()),
            subtitle: join_known(&[&run.repo, &run.branch, &when_text(run.at, now)]),
            source: SharedString::from(short_repo(&run.repo)),
            moment: SharedString::from(when_text(run.at, now)),
        })
        .collect();

    ShipView {
        merged_today: SharedString::from(merged_today.to_string()),
        failed_runs: SharedString::from(data.failed.len().to_string()),
        shipped,
        failed,
        shipped_empty: SharedString::from("Nothing merged lately."),
        failed_empty: SharedString::from("All green."),
    }
}

/// Sample merged PRs and failed Actions runs used by the view tests and the preview.
pub fn sample_ship(now: Timestamp) -> ShipData {
    ShipData {
        error: None,
        shipped: vec![
            ShippedPullRequest {
                title: "Add AI Usages page".to_owned(),
                repo: "glance".to_owned(),
                number: 142,
                at: offset(now, -2 * 3600),
                deploy: "success".to_owned(),
            },
            ShippedPullRequest {
                title: "Fix notch insets".to_owned(),
                repo: "glance".to_owned(),
                number: 141,
                at: offset(now, -7 * 3600),
                deploy: "running".to_owned(),
            },
            ShippedPullRequest {
                title: "Update screenshots".to_owned(),
                repo: "phonebox-config".to_owned(),
                number: 205,
                at: offset(now, -30 * 3600),
                deploy: "success".to_owned(),
            },
            ShippedPullRequest {
                title: "Improve weather cache".to_owned(),
                repo: "glance".to_owned(),
                number: 139,
                at: offset(now, -3 * 86_400),
                deploy: "failure".to_owned(),
            },
        ],
        failed: vec![
            FailedAction {
                name: "Android release".to_owned(),
                repo: "glance".to_owned(),
                branch: "main".to_owned(),
                at: offset(now, -45 * 60),
            },
            FailedAction {
                name: "Deploy screens".to_owned(),
                repo: "phonebox-config".to_owned(),
                branch: "main".to_owned(),
                at: offset(now, -5 * 3600),
            },
        ],
    }
}

/// Slint-ready values for the AI Usages page.
#[derive(Clone, Debug, PartialEq)]
pub struct UsagesView {
    /// Providers shown large, in display order.
    pub featured: Vec<UsageColumnView>,
    /// Every other provider, as compact tiles.
    pub tiles: Vec<UsageTileView>,
    /// Changes when the featured set does.
    pub key: SharedString,
    /// The featured provider was chosen by a tap.
    pub pinned: bool,
    /// Text shown when no provider has data.
    pub empty: SharedString,
}

/// Empty state when no provider has any data.
pub const USAGES_EMPTY: &str =
    "Use Claude Code or Codex on your PC, or add an OpenCode Go key in Settings.";
/// Meters at or above this percentage use the warning colour.
const WARN_PCT: f64 = 80.0;

/// The fetched OpenCode Go figures as a provider; `None` without data.
pub fn opencode_provider(source: &SourceState<GoUsage>) -> Option<UsageProvider> {
    let (usage, at) = source.data()?;
    let meters: Vec<UsageMeter> = [
        ("rolling", "5-hour"),
        ("weekly", "Weekly"),
        ("monthly", "Monthly"),
    ]
    .into_iter()
    .filter_map(|(key, label)| {
        let meter = usage.meters.iter().find(|meter| meter.key == key)?;
        Some(UsageMeter {
            label: label.to_owned(),
            pct: meter.percent.clamp(0.0, 100.0),
            resets_at: meter.resets_at,
            limited: meter.limited,
        })
    })
    .collect();
    (!meters.is_empty()).then(|| UsageProvider {
        id: ProviderId::OpenCodeGo,
        name: ProviderId::OpenCodeGo.name().to_owned(),
        at,
        meters,
        error: source.error().map(str::to_owned),
    })
}

/// Percent to show now: a passed reset is 0, a reached limit is 100.
fn shown_pct(meter: &UsageMeter, now: Timestamp) -> f64 {
    if meter
        .resets_at
        .is_some_and(|reset| millis(reset) <= millis(now))
    {
        0.0
    } else if meter.limited {
        100.0
    } else {
        meter.pct.clamp(0.0, 100.0)
    }
}

/// Length of a window by its name.
fn window_seconds(label: &str) -> Option<i64> {
    let hours = match label {
        "5-hour" => 5,
        "Daily" => 24,
        "Weekly" => 7 * 24,
        "Monthly" => 30 * 24,
        _ => return None,
    };
    Some(hours * 3600)
}

/// Where the window ends up if use goes on at its average rate so far. `None` early in a window,
/// when the average says little.
fn pace_text(meter: &UsageMeter, now: Timestamp) -> Option<String> {
    let reset = meter.resets_at?;
    let window = window_seconds(&meter.label)?;
    let left = reset.as_second().saturating_sub(now.as_second());
    let elapsed = window - left;
    if meter.limited || left <= 0 || elapsed < window / 10 || !(1.0..100.0).contains(&meter.pct) {
        return None;
    }
    let rate = meter.pct / elapsed as f64;
    let at_reset = meter.pct + rate * left as f64;
    if at_reset < 100.0 {
        return Some(format!("On pace for {}% by then", at_reset.round() as i64));
    }
    let full = now.as_second() + ((100.0 - meter.pct) / rate) as i64;
    let full = Timestamp::from_second(full).ok()?;
    Some(format!("At this pace, full {}", short_reset(full, now)))
}

/// `950`, `1.2K`, `130K`, `15.4M`.
fn compact_count(count: u64) -> String {
    let (unit, suffix) = match count {
        0..1_000 => return count.to_string(),
        1_000..999_500 => (1e3, "K"),
        999_500..999_500_000 => (1e6, "M"),
        _ => (1e9, "B"),
    };
    let value = count as f64 / unit;
    if value < 99.95 {
        let text = format!("{value:.1}");
        format!("{}{suffix}", text.trim_end_matches(".0"))
    } else {
        format!("{value:.0}{suffix}")
    }
}

/// `claude-opus-5-6` as `Opus 5.6`, `gpt-5.6-sol` as `GPT-5.6 Sol`; others stay as they are.
fn model_name(id: &str) -> String {
    // Resellers put themselves in front: `us.anthropic.claude-…`, `accounts/…/models/…`.
    let id = id.rsplit('/').next().unwrap_or(id);
    let id = id.find("claude-").map_or(id, |start| &id[start..]);
    let title = |word: &str| -> String {
        let mut chars = word.chars();
        chars.next().map_or_else(String::new, |first| {
            first.to_ascii_uppercase().to_string() + chars.as_str()
        })
    };
    if let Some(rest) = id.strip_prefix("gpt-") {
        let mut words = rest.split('-');
        let version = words.next().unwrap_or_default();
        return words.fold(format!("GPT-{version}"), |name, word| {
            format!("{name} {}", title(word))
        });
    }
    let Some(rest) = id.strip_prefix("claude-") else {
        return id.to_owned();
    };
    let number = |word: &&str| word.len() <= 2 && word.bytes().all(|b| b.is_ascii_digit());
    let words: Vec<&str> = rest.split('-').collect();
    let version: Vec<&str> = words.iter().copied().filter(number).collect();
    let name: Vec<String> = words
        .iter()
        .filter(|word| word.bytes().all(|b| b.is_ascii_alphabetic()))
        .map(|word| title(word))
        .collect();
    format!("{} {}", name.join(" "), version.join("."))
        .trim()
        .to_owned()
}

/// Builds the activity card: today's totals, a bar per day and the models' shares. Hidden without
/// any use in the days shown, `today` being the phone's date.
pub fn build_activity_view(
    activity: Option<&AiActivity>,
    today: jiff::civil::Date,
) -> ActivityView {
    let Some(activity) = activity else {
        return ActivityView::default();
    };
    // Days that passed since the helper sent this. A PC ahead of the phone counts as today.
    let passed = usize::try_from((today - activity.day).get_days()).unwrap_or(0);
    let last = activity.day.max(today);
    let day = |days: &[DayActivity; ACTIVITY_DAYS], index: usize| {
        days.get(index + passed).copied().unwrap_or_default()
    };
    let total = |index: usize, value: fn(&DayActivity) -> u64| -> u64 {
        activity
            .tools
            .iter()
            .map(|(_, days)| value(&day(days, index)))
            .fold(0, u64::saturating_add)
    };
    let written: Vec<u64> = (0..ACTIVITY_DAYS)
        .map(|index| total(index, |day| day.written))
        .collect();
    let most = written.iter().copied().max().unwrap_or(0);
    if most == 0 {
        return ActivityView::default();
    }
    let now = ACTIVITY_DAYS - 1;
    let part = |id: ProviderId, index: usize| -> f32 {
        activity
            .tools
            .iter()
            .filter(|(tool, _)| *tool == id)
            .map(|(_, days)| (day(days, index).written as f64 / most as f64) as f32)
            .sum()
    };
    let bars: Vec<ActivityBarView> = written
        .iter()
        .enumerate()
        .map(|(index, count)| {
            let back = i64::try_from(now - index).unwrap_or(0);
            let date = last.saturating_sub(jiff::Span::new().days(back));
            ActivityBarView {
                label: SharedString::from(if index == now {
                    "Today".to_owned()
                } else {
                    date.strftime("%a").to_string()
                }),
                value: SharedString::from(if *count == 0 {
                    String::new()
                } else {
                    compact_count(*count)
                }),
                claude: part(ProviderId::Claude, index),
                codex: part(ProviderId::Codex, index),
                today: index == now,
            }
        })
        .collect();
    let all_models: u64 = activity
        .models
        .iter()
        .map(|(_, written)| *written)
        .fold(0, u64::saturating_add);
    let models: Vec<ActivityModelView> = activity
        .models
        .iter()
        .take(3)
        .map(|(id, written)| {
            let share = *written as f64 / all_models.max(1) as f64;
            ActivityModelView {
                name: SharedString::from(model_name(id)),
                pct: SharedString::from(format!("{}%", percent_text(share * 100.0))),
                bar: share as f32,
            }
        })
        .collect();
    let text = |count: u64| SharedString::from(compact_count(count));
    ActivityView {
        known: true,
        written: text(written[now]),
        read: text(total(now, |day| day.read)),
        replies: text(total(now, |day| day.replies)),
        sessions: text(total(now, |day| day.sessions)),
        both: activity
            .tools
            .iter()
            .filter(|(_, days)| (0..ACTIVITY_DAYS).any(|index| day(days, index).written > 0))
            .count()
            > 1,
        bars: ModelRc::new(VecModel::from(bars)),
        models: ModelRc::new(VecModel::from(models)),
    }
}

fn meter_view(meter: &UsageMeter, now: Timestamp, include_span: bool) -> UsageMeterView {
    let pct = shown_pct(meter, now);
    let reset = match meter.resets_at {
        Some(reset) if millis(reset) <= millis(now) => "Reset".to_owned(),
        Some(reset) if meter.limited => {
            format!("Limit reached \u{00b7} resets {}", short_reset(reset, now))
        }
        Some(reset) if include_span => format!(
            "Resets {} \u{00b7} in {}",
            short_reset(reset, now),
            span_text(millis(reset) - millis(now))
        ),
        Some(reset) => format!("Resets {}", short_reset(reset, now)),
        None if meter.limited => "Limit reached".to_owned(),
        None => String::new(),
    };
    UsageMeterView {
        pace: SharedString::from(pace_text(meter, now).unwrap_or_default()),
        label: SharedString::from(meter.label.as_str()),
        pct: SharedString::from(percent_text(pct)),
        bar: (pct / 100.0) as f32,
        reset: SharedString::from(reset),
        warn: pct >= WARN_PCT,
    }
}

fn accent(id: ProviderId) -> Color {
    Color::from_argb_encoded(0xff00_0000 | id.accent())
}

fn column_view(provider: &UsageProvider, now: Timestamp, include_span: bool) -> UsageColumnView {
    let mut age = format!(
        "{} ago",
        age_compact(millis(now).saturating_sub(millis(provider.at)))
    );
    if let Some(error) = &provider.error {
        age = format!("{error} \u{00b7} {age}");
    }
    let mut meters = provider
        .meters
        .iter()
        .map(|meter| meter_view(meter, now, include_span));
    let hero = meters.next().unwrap_or_default();
    let rest: Vec<UsageMeterView> = meters.collect();
    UsageColumnView {
        id: SharedString::from(provider.id.key()),
        name: SharedString::from(provider.name.as_str()),
        accent: accent(provider.id),
        age: SharedString::from(age),
        hero,
        rest: ModelRc::new(VecModel::from(rest)),
    }
}

fn tile_view(provider: &UsageProvider, now: Timestamp) -> UsageTileView {
    let pct = provider
        .meters
        .iter()
        .map(|meter| shown_pct(meter, now))
        .fold(0.0, f64::max);
    UsageTileView {
        id: SharedString::from(provider.id.key()),
        name: SharedString::from(provider.name.as_str()),
        accent: accent(provider.id),
        pct: SharedString::from(percent_text(pct)),
        bar: (pct / 100.0) as f32,
        warn: pct >= WARN_PCT,
    }
}

/// Builds the AI Usages page from what the tracker knows.
pub fn build_usages_view(
    focus: &UsageFocus,
    opencode: &SourceState<GoUsage>,
    now: Timestamp,
) -> UsagesView {
    let ids = focus.featured(now);
    let include_span = ids.len() < 3;
    let mut featured = Vec::new();
    let mut tiles = Vec::new();
    for provider in focus.providers() {
        if ids.contains(&provider.id) {
            featured.push(column_view(provider, now, include_span));
        } else {
            tiles.push(tile_view(provider, now));
        }
    }
    let key: Vec<&str> = ids.iter().map(|id| id.key()).collect();
    let empty = match opencode {
        _ if !featured.is_empty() => String::new(),
        SourceState::Loading => "Checking OpenCode Go usage\u{2026}".to_owned(),
        SourceState::Failed(message, None) => format!("OpenCode Go: {message}"),
        _ => USAGES_EMPTY.to_owned(),
    };
    UsagesView {
        featured,
        tiles,
        key: SharedString::from(key.join(",")),
        pinned: focus.pinned().is_some(),
        empty: SharedString::from(empty),
    }
}

/// Feeds the latest helper and OpenCode figures into the tracker. Helper figures
/// stay with their age once the helper stops sending them.
pub fn observe_usages(
    focus: &mut UsageFocus,
    helper: &[UsageProvider],
    opencode: &SourceState<GoUsage>,
    now: Timestamp,
) {
    for provider in helper {
        focus.observe(provider, now);
    }
    match opencode_provider(opencode) {
        Some(provider) => focus.observe(&provider, now),
        None => focus.forget(ProviderId::OpenCodeGo),
    }
}

/// Copies the tracker's current page into the UI.
pub fn render_usages(
    ui: &GlanceApp,
    focus: &mut UsageFocus,
    opencode: &SourceState<GoUsage>,
    now: Timestamp,
) {
    focus.expire(now);
    let view = build_usages_view(focus, opencode, now);
    ui.set_usage_featured(ModelRc::new(VecModel::from(view.featured)));
    ui.set_usage_tiles(ModelRc::new(VecModel::from(view.tiles)));
    ui.set_usage_pinned(view.pinned);
    ui.set_usage_empty(view.empty);
    ui.set_usage_key(view.key);
    let today = jiff::tz::TimeZone::system().to_datetime(now).date();
    ui.set_usage_activity(build_activity_view(focus.activity.as_ref(), today));
}

/// Wires tile taps (pin) and the pill (back to automatic).
pub fn bind_usages(
    ui: &GlanceApp,
    focus: &Rc<RefCell<UsageFocus>>,
    now: impl Fn() -> Timestamp + Clone + 'static,
) {
    {
        let weak = ui.as_weak();
        let focus = focus.clone();
        let now = now.clone();
        ui.on_usage_pin(move |id| {
            if let Some(ui) = weak.upgrade()
                && let Some(id) = ProviderId::from_key(&id)
            {
                let now = now();
                let opencode = crate::remote::snapshot().opencode;
                let mut focus = focus.borrow_mut();
                focus.pin(id, now);
                render_usages(&ui, &mut focus, &opencode, now);
            }
        });
    }
    let weak = ui.as_weak();
    let focus = focus.clone();
    ui.on_usage_auto(move || {
        if let Some(ui) = weak.upgrade() {
            let opencode = crate::remote::snapshot().opencode;
            let mut focus = focus.borrow_mut();
            focus.unpin();
            render_usages(&ui, &mut focus, &opencode, now());
        }
    });
}

fn github_work_data(github: &SourceState<crate::remote::GithubSnapshot>) -> Option<WorkData> {
    let github_work = match github {
        SourceState::NoKey => return None,
        SourceState::Loading => GithubWork {
            review_requests: Vec::new(),
            my_prs: Vec::new(),
            error: Some("Loading GitHub\u{2026}".to_owned()),
        },
        state => match state.data() {
            Some((snap, _)) => {
                let mut work = snap.work.clone();
                if let Some(error) = state.error() {
                    work.error = Some(error.to_owned());
                }
                work
            }
            None => GithubWork {
                review_requests: Vec::new(),
                my_prs: Vec::new(),
                error: state.error().map(str::to_owned),
            },
        },
    };
    Some(WorkData {
        sessions: Vec::new(),
        github: Some(github_work),
    })
}

/// Sessions view built from the remote snapshot. AI sessions are not reported yet.
pub fn sessions_from_remote(snapshot: &RemoteSnapshot, now: Timestamp) -> SessionsView {
    let data = github_work_data(&snapshot.github);
    let mut view = build_sessions_view(data.as_ref(), now);
    if data.is_some() {
        view.working = SharedString::from("\u{2013}");
        view.list_empty = SharedString::from("No AI sessions reported.");
    } else {
        view.github_empty = SharedString::from("Add a GitHub token in Settings.");
    }
    view
}

/// Ship view built from the remote snapshot.
pub fn ship_from_remote(snapshot: &RemoteSnapshot, now: Timestamp) -> ShipView {
    match &snapshot.github {
        SourceState::NoKey => {
            let mut view = build_ship_view(None, now);
            view.shipped_empty = SharedString::from("Add a GitHub token in Settings.");
            view.failed_empty = SharedString::from("Add a GitHub token in Settings.");
            view
        }
        state => match state.data() {
            Some((snap, _)) => {
                let mut view = build_ship_view(Some(&snap.ship), now);
                if let Some(error) = state.error() {
                    view.failed_empty = SharedString::from(error);
                } else if let Some(error) = &snap.work.error {
                    view.failed_empty = SharedString::from(error.as_str());
                }
                view
            }
            None => {
                let mut view = build_ship_view(None, now);
                let text = state.error().unwrap_or("Loading GitHub\u{2026}");
                view.shipped_empty = SharedString::from(text);
                view.failed_empty = SharedString::from(text);
                view
            }
        },
    }
}

/// Sample OpenCode Go figures for previews and tests.
fn sample_go(now: Timestamp) -> SourceState<GoUsage> {
    let meter = |key: &str, percent: f64, seconds: i64| crate::remote::GoMeter {
        key: key.to_owned(),
        percent,
        limited: false,
        resets_at: Some(offset(now, seconds)),
    };
    let usage = GoUsage {
        meters: vec![
            meter("rolling", 34.0, 2 * 3600 + 900),
            meter("weekly", 58.0, 3 * 86_400),
            meter("monthly", 21.0, 12 * 86_400),
        ],
    };
    SourceState::Ready(usage, offset(now, -180))
}

/// Sample helper providers: Claude and Codex.
fn sample_helper_usage(now: Timestamp) -> Vec<UsageProvider> {
    let provider = |id: ProviderId, age: i64, five: f64, weekly: f64| UsageProvider {
        id,
        name: id.name().to_owned(),
        at: offset(now, -age),
        meters: [
            ("5-hour", five, 2 * 3600 + 20 * 60),
            ("Weekly", weekly, 3 * 86_400 + 4 * 3600),
        ]
        .into_iter()
        .map(|(label, pct, reset)| UsageMeter {
            label: label.to_owned(),
            pct,
            resets_at: Some(offset(now, reset)),
            limited: false,
        })
        .collect(),
        error: None,
    };
    vec![
        provider(ProviderId::Claude, 120, 38.0, 61.0),
        provider(ProviderId::Codex, 540, 86.0, 27.0),
    ]
}

/// Sample week of Claude Code and Codex use.
fn sample_activity(now: Timestamp) -> AiActivity {
    let days = |written: [u64; ACTIVITY_DAYS]| {
        written.map(|written| DayActivity {
            written,
            read: written * 110,
            replies: written / 1_450,
            sessions: written.div_ceil(90_000),
        })
    };
    AiActivity {
        day: jiff::tz::TimeZone::system().to_datetime(now).date(),
        tools: vec![
            (
                ProviderId::Claude,
                days([212_000, 388_000, 96_000, 0, 304_000, 646_000, 229_000]),
            ),
            (
                ProviderId::Codex,
                days([64_000, 0, 121_000, 0, 88_000, 42_000, 57_000]),
            ),
        ],
        models: vec![
            ("claude-opus-5-6".to_owned(), 1_130_000),
            ("claude-sonnet-5-6".to_owned(), 745_000),
            ("gpt-5.6-sol".to_owned(), 372_000),
        ],
    }
}

/// Codex with a single monthly window, used up.
fn sample_month(now: Timestamp) -> UsageProvider {
    UsageProvider {
        id: ProviderId::Codex,
        name: ProviderId::Codex.name().to_owned(),
        at: offset(now, -60),
        meters: vec![UsageMeter {
            label: "Monthly".to_owned(),
            pct: 100.0,
            resets_at: Some(offset(now, 29 * 86_400)),
            limited: false,
        }],
        error: None,
    }
}

/// Sample tracker where the given providers changed a minute ago.
fn sample_focus(now: Timestamp, in_use: &[ProviderId]) -> UsageFocus {
    let go = sample_go(now);
    let mut providers = sample_helper_usage(now);
    providers.extend(opencode_provider(&go));
    let mut focus = UsageFocus::default();
    for provider in &providers {
        let mut before = provider.clone();
        if in_use.contains(&before.id) {
            for meter in &mut before.meters {
                meter.pct -= 1.0;
            }
        }
        focus.observe(&before, offset(now, -120));
    }
    for provider in &providers {
        focus.observe(provider, offset(now, -60));
    }
    focus
}

/// Preview-only: shows one of the `usages-*` sample states, or `opencode` alone.
pub fn apply_preview_usages(ui: &GlanceApp, state: &str, now: Timestamp) {
    use ProviderId::{Claude, Codex, OpenCodeGo};
    let go = sample_go(now);
    let mut focus = match state {
        "usages-one" => sample_focus(now, &[Claude]),
        // Codex as a plan with one monthly window reports it.
        "usages-month" => {
            let mut focus = sample_focus(now, &[]);
            focus.observe(&sample_month(now), now);
            focus.pin(Codex, now);
            focus
        }
        // Without Claude Code figures, the others in use share the page.
        "usages-two" => {
            let mut focus = sample_focus(now, &[Codex, OpenCodeGo]);
            focus.forget(Claude);
            focus
        }
        "usages-pinned" => {
            let mut focus = sample_focus(now, &[Claude]);
            focus.pin(Codex, now);
            focus
        }
        _ => {
            crate::remote::set_preview_opencode(go.clone());
            let mut focus = UsageFocus::default();
            observe_usages(&mut focus, &[], &go, now);
            focus
        }
    };
    if state == "usages-activity" {
        focus = UsageFocus::default();
    }
    if state != "usages-one" {
        focus.activity = Some(sample_activity(now));
    }
    render_usages(ui, &mut focus, &go, now);
}

/// Preview-only: shows the given figures on the AI Usages page.
pub fn show_usages(ui: &GlanceApp, mut focus: UsageFocus, now: Timestamp) {
    render_usages(ui, &mut focus, &sample_go(now), now);
}

/// Preview-only: shows sample AI sessions and GitHub queue on the Sessions page.
pub fn apply_preview_sessions(ui: &GlanceApp, now: Timestamp) {
    show_sessions(ui, &sample_work(now), now);
}

/// Preview-only: shows the given data on the Sessions page.
pub fn show_sessions(ui: &GlanceApp, data: &WorkData, now: Timestamp) {
    let sessions = build_sessions_view(Some(data), now);
    ui.set_sessions_working(sessions.working);
    ui.set_sessions_reviews(sessions.reviews);
    ui.set_sessions_github(ModelRc::new(VecModel::from(sessions.github)));
}

/// Preview-only: shows sample merged PRs and failed runs on the Ship page.
pub fn apply_preview_ship(ui: &GlanceApp, now: Timestamp) {
    show_ship(ui, &sample_ship(now), now);
}

/// Preview-only: shows the given data on the Ship page.
pub fn show_ship(ui: &GlanceApp, data: &ShipData, now: Timestamp) {
    let ship = build_ship_view(Some(data), now);
    ui.set_ship_merged_today(ship.merged_today);
    ui.set_ship_failed_runs(ship.failed_runs);
    ui.set_ship_shipped(ModelRc::new(VecModel::from(ship.shipped)));
    ui.set_ship_failed(ModelRc::new(VecModel::from(ship.failed)));
    ui.set_ship_shipped_empty(ship.shipped_empty);
    ui.set_ship_failed_empty(ship.failed_empty);
}

/// Fresh helper-owned data passed to the AI Usages and Ship pages.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HelperWork {
    /// Fresh AI usage from the selected helper.
    pub usage: Vec<UsageProvider>,
    /// Last AI activity from the selected helper.
    pub activity: Option<AiActivity>,
    /// Fresh AI sessions and GitHub work from the selected helper.
    pub work: Option<WorkData>,
    /// Fresh merged PRs and failed runs from the selected helper.
    pub ship: Option<ShipData>,
}

fn ship_from_helper(data: &ShipData, now: Timestamp) -> ShipView {
    let mut view = build_ship_view(Some(data), now);
    if let Some(error) = &data.error {
        if data.shipped.is_empty() {
            view.shipped_empty = SharedString::from(error.as_str());
        }
        if data.failed.is_empty() {
            view.failed_empty = SharedString::from(error.as_str());
        }
    }
    view
}

fn sessions_with_helper(
    snapshot: &RemoteSnapshot,
    helper_work: Option<&WorkData>,
    now: Timestamp,
) -> SessionsView {
    let Some(helper_work) = helper_work else {
        return sessions_from_remote(snapshot, now);
    };
    let mut data = helper_work.clone();
    if data.github.is_none() {
        data.github = github_work_data(&snapshot.github).and_then(|work| work.github);
    }
    build_sessions_view(Some(&data), now)
}

/// Applies AI Usages and Ship values to the UI from the remote
/// snapshot, preferring fresh helper topics where present.
pub fn apply_to_ui(
    ui: &GlanceApp,
    now: Timestamp,
    phase: &str,
    helper: &HelperWork,
    focus: &mut UsageFocus,
) {
    let snapshot = crate::remote::snapshot();
    observe_usages(focus, &helper.usage, &snapshot.opencode, now);
    if helper.activity.is_some() {
        focus.activity.clone_from(&helper.activity);
    }
    render_usages(ui, focus, &snapshot.opencode, now);

    let sessions = sessions_with_helper(&snapshot, helper.work.as_ref(), now);
    ui.set_sessions_working(sessions.working);
    ui.set_sessions_reviews(sessions.reviews);
    ui.set_sessions_github(ModelRc::new(VecModel::from(sessions.github)));

    let ship = match &helper.ship {
        Some(ship) => ship_from_helper(ship, now),
        None => ship_from_remote(&snapshot, now),
    };
    ui.set_ship_merged_today(ship.merged_today);
    ui.set_ship_failed_runs(ship.failed_runs);
    ui.set_ship_shipped(ModelRc::new(VecModel::from(ship.shipped)));
    ui.set_ship_failed(ModelRc::new(VecModel::from(ship.failed)));
    ui.set_ship_shipped_empty(ship.shipped_empty);
    ui.set_ship_failed_empty(ship.failed_empty);
    ui.set_insights_phase(SharedString::from(phase));
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use slint::{ComponentHandle, Model};

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    #[test]
    fn sessions_tallies_and_rows_match_phonebox_wording() {
        let now = at("2026-12-16T12:09:00Z");
        let data = sample_work(now);
        let view = build_sessions_view(Some(&data), now);
        assert_eq!(view.working.as_str(), "2");
        assert_eq!(view.reviews.as_str(), "2");
        assert_eq!(view.sessions.len(), 4);
        assert_eq!(view.sessions[0].dot.as_str(), "busy");
        assert_eq!(view.sessions[0].title.as_str(), "glance");
        assert_eq!(
            view.sessions[0].subtitle.as_str(),
            "Claude \u{00b7} busy \u{00b7} 4 min"
        );
        assert_eq!(
            view.sessions[1].subtitle.as_str(),
            "Claude \u{00b7} needs you \u{00b7} 12 min"
        );
        assert_eq!(view.github.len(), 4);
        assert_eq!(view.github[0].dot.as_str(), "ok");
        assert_eq!(
            view.github[0].subtitle.as_str(),
            "Review \u{00b7} phonebox-config #214"
        );
        assert_eq!(view.github[1].dot.as_str(), "run");
        assert_eq!(
            view.github[2].subtitle.as_str(),
            "Approved \u{00b7} checks passed"
        );
        assert_eq!(view.github[3].dot.as_str(), "fail");
        assert_eq!(
            view.github[3].subtitle.as_str(),
            "Yours \u{00b7} checks failed"
        );
    }

    #[test]
    fn sessions_empty_state_shows_dashes_and_prompts() {
        let now = at("2026-12-16T12:09:00Z");
        let view = build_sessions_view(None, now);
        assert_eq!(view.working.as_str(), "\u{2013}");
        assert_eq!(view.reviews.as_str(), "\u{2013}");
        assert!(view.sessions.is_empty());
        assert!(view.github.is_empty());
        assert_eq!(view.list_empty.as_str(), "No AI sessions reported.");
        assert_eq!(view.github_empty.as_str(), "No GitHub data yet.");

        let no_github = WorkData {
            sessions: Vec::new(),
            github: None,
        };
        let view = build_sessions_view(Some(&no_github), now);
        assert_eq!(view.reviews.as_str(), "\u{2013}");
        assert_eq!(view.github_empty.as_str(), "GitHub not connected.");

        let error = WorkData {
            sessions: Vec::new(),
            github: Some(GithubWork {
                review_requests: Vec::new(),
                my_prs: Vec::new(),
                error: Some("GitHub token missing".to_owned()),
            }),
        };
        let view = build_sessions_view(Some(&error), now);
        assert_eq!(view.github_empty.as_str(), "GitHub token missing");
    }

    #[test]
    fn ship_counts_today_and_formats_deploy_lines() {
        let now = at("2026-12-16T12:09:00Z");
        let data = sample_ship(now);
        let view = build_ship_view(Some(&data), now);
        assert_eq!(view.merged_today.as_str(), "2");
        assert_eq!(view.failed_runs.as_str(), "2");
        assert_eq!(view.shipped.len(), 4);
        assert_eq!(view.shipped[0].dot.as_str(), "success");
        assert_eq!(view.shipped[0].title.as_str(), "Add AI Usages page");
        assert_eq!(
            view.shipped[0].subtitle.as_str(),
            "glance #142 \u{00b7} deployed \u{00b7} 2 h ago"
        );
        assert_eq!(view.shipped[1].dot.as_str(), "running");
        assert!(view.shipped[1].subtitle.as_str().contains("deploying"));
        assert!(view.shipped[3].subtitle.as_str().contains("deploy failed"));
        assert_eq!(view.failed[0].dot.as_str(), "failure");
        assert_eq!(view.failed[0].title.as_str(), "Android release");
        assert_eq!(
            view.failed[0].subtitle.as_str(),
            "glance \u{00b7} main \u{00b7} 45 min ago"
        );
    }

    #[test]
    fn ship_empty_state_uses_placeholders_and_prompts() {
        let now = at("2026-12-16T12:09:00Z");
        let view = build_ship_view(None, now);
        assert_eq!(view.merged_today.as_str(), "\u{2013}");
        assert_eq!(view.failed_runs.as_str(), "\u{2013}");
        assert!(view.shipped.is_empty());
        assert!(view.failed.is_empty());
        assert_eq!(view.shipped_empty.as_str(), "No GitHub data yet.");
        assert_eq!(view.failed_empty.as_str(), "No GitHub data yet.");
    }

    #[test]
    fn odd_figures_and_names_stay_readable() {
        assert_eq!(percent_text(0.0), "0");
        assert_eq!(percent_text(0.4), "<1");
        assert_eq!(percent_text(99.6), "99");
        assert_eq!(percent_text(100.0), "100");
        assert_eq!(short_repo("glance"), "glance");
        assert_eq!(
            short_repo("northwind-industries-holdings"),
            "northwind-industr\u{2026}"
        );
        assert_eq!(join_known(&["x", "", "1 min"]).as_str(), "x \u{00b7} 1 min");
        assert_eq!(
            model_name("us.anthropic.claude-sonnet-4-5-20250929-v1:0"),
            "Sonnet 4.5"
        );
        assert_eq!(model_name("accounts/fireworks/models/glm-5"), "glm-5");
    }

    #[test]
    fn deploy_words_match_phonebox() {
        assert_eq!(deploy_word("success"), "deployed");
        assert_eq!(deploy_word("failure"), "deploy failed");
        assert_eq!(deploy_word("timed_out"), "deploy timed out");
        assert_eq!(deploy_word("cancelled"), "deploy cancelled");
        assert_eq!(deploy_word("running"), "deploying");
        assert_eq!(deploy_word("none"), "merged");
        assert_eq!(deploy_word("other"), "other");
    }

    #[test]
    fn age_and_span_wording_match_phonebox() {
        assert_eq!(age_text(60_000), "1 min");
        assert_eq!(age_text(4 * 60_000), "4 min");
        assert_eq!(age_text(2 * 3_600_000), "2 h");
        assert_eq!(age_text(26 * 3_600_000), "1 day");
        assert_eq!(age_text(3 * 86_400_000), "3 days");
        assert_eq!(span_text(45 * 60_000), "45 min");
        assert_eq!(span_text(2 * 3_600_000 + 15 * 60_000), "2 h 15 min");
        assert_eq!(span_text(25 * 3_600_000), "1 day 1 h");
        assert_eq!(span_text(3 * 86_400_000), "3 days");
        assert_eq!(age_compact(59_000), "1m");
        assert_eq!(age_compact(4 * 60_000), "4m");
        assert_eq!(age_compact(2 * 3_600_000), "2h");
        assert_eq!(age_compact(26 * 3_600_000), "1d");
        assert_eq!(age_compact(3 * 86_400_000), "3d");
    }

    fn go_usage(now: Timestamp) -> GoUsage {
        use crate::remote::GoMeter;
        GoUsage {
            meters: vec![
                GoMeter {
                    key: "rolling".to_owned(),
                    percent: 12.0,
                    limited: false,
                    resets_at: Some(offset(now, 3600)),
                },
                GoMeter {
                    key: "weekly".to_owned(),
                    percent: 40.4,
                    limited: false,
                    resets_at: Some(offset(now, 3 * 86_400)),
                },
                GoMeter {
                    key: "monthly".to_owned(),
                    percent: 100.0,
                    limited: true,
                    resets_at: Some(offset(now, 10 * 86_400)),
                },
            ],
        }
    }

    #[test]
    fn usages_empty_states_follow_the_opencode_source() {
        let now = at("2026-12-19T12:00:00Z");
        let focus = UsageFocus::default();
        let none = build_usages_view(&focus, &SourceState::NoKey, now);
        assert!(none.featured.is_empty() && none.tiles.is_empty());
        assert_eq!(none.empty.as_str(), USAGES_EMPTY);
        let loading = build_usages_view(&focus, &SourceState::Loading, now);
        assert!(loading.empty.contains("Checking"));
        let failed = SourceState::Failed("Key rejected".to_owned(), None);
        let rejected = build_usages_view(&focus, &failed, now);
        assert_eq!(rejected.empty.as_str(), "OpenCode Go: Key rejected");
    }

    #[test]
    fn opencode_alone_is_featured_with_every_meter() {
        let now = at("2026-12-19T12:00:00Z");
        let state = SourceState::Ready(go_usage(now), offset(now, -120));
        let mut focus = UsageFocus::default();
        observe_usages(&mut focus, &[], &state, now);
        let view = build_usages_view(&focus, &state, now);
        assert_eq!(view.featured.len(), 1);
        assert!(view.tiles.is_empty() && view.empty.is_empty());
        let go = &view.featured[0];
        assert_eq!(go.name.as_str(), "OpenCode Go");
        assert_eq!(go.hero.label.as_str(), "5-hour");
        assert_eq!(go.hero.pct.as_str(), "12");
        assert_eq!(go.age.as_str(), "2m ago");
        let rest: Vec<UsageMeterView> = go.rest.iter().collect();
        assert_eq!(rest[0].pct.as_str(), "40");
        assert_eq!(rest[1].label.as_str(), "Monthly");
        assert!(rest[1].warn);
        assert!(rest[1].reset.starts_with("Limit reached"));
    }

    #[test]
    fn claude_code_leads_and_the_rest_are_tiles() {
        use ProviderId::{Claude, Codex, OpenCodeGo};
        let now = at("2026-12-19T12:00:00Z");
        let go = sample_go(now);
        let ids = |view: &UsagesView| -> Vec<String> {
            view.featured.iter().map(|c| c.id.to_string()).collect()
        };

        let one = build_usages_view(&sample_focus(now, &[Claude]), &go, now);
        assert_eq!(ids(&one), ["claude"]);
        assert_eq!(one.tiles.len(), 2);
        // The tile shows the highest meter.
        assert_eq!(one.tiles[0].pct.as_str(), "86");
        assert!(one.tiles[0].warn);
        assert_eq!(one.tiles[1].pct.as_str(), "58");
        assert!(one.featured[0].hero.reset.contains(" \u{00b7} in "));

        // Without Claude Code figures the ones in use share the page.
        let mut focus = sample_focus(now, &[Codex, OpenCodeGo]);
        assert_eq!(ids(&build_usages_view(&focus, &go, now)), ["claude"]);
        focus.forget(Claude);
        let two = build_usages_view(&focus, &go, now);
        assert_eq!(ids(&two), ["codex", "opencode"]);
        assert!(two.tiles.is_empty());
        assert_eq!(two.key.as_str(), "codex,opencode");
    }

    #[test]
    fn pace_projects_the_window_and_stays_quiet_early() {
        let now = at("2026-12-19T12:00:00Z");
        let meter = |pct: f64, left: i64| UsageMeter {
            label: "5-hour".to_owned(),
            pct,
            resets_at: Some(offset(now, left)),
            limited: false,
        };
        // Half the window used 20%.
        let half = pace_text(&meter(20.0, 9_000), now).unwrap();
        assert_eq!(half, "On pace for 40% by then");
        // 80% in half the window is full after another 37.5 minutes.
        let full = pace_text(&meter(80.0, 9_000), now).unwrap();
        let expected = short_reset(offset(now, 2_250), now);
        assert_eq!(full, format!("At this pace, full {expected}"));
        assert!(pace_text(&meter(20.0, 17_000), now).is_none());
        assert!(pace_text(&meter(20.0, -5), now).is_none());
        assert!(pace_text(&meter(0.0, 9_000), now).is_none());
        assert!(pace_text(&meter(100.0, 9_000), now).is_none());
    }

    #[test]
    fn counts_and_model_names_are_short() {
        for (count, text) in [
            (0, "0"),
            (999, "999"),
            (1_000, "1K"),
            (1_240, "1.2K"),
            (129_842, "130K"),
            (999_499, "999K"),
            (999_500, "1M"),
            (15_424_000, "15.4M"),
            (2_500_000_000, "2.5B"),
        ] {
            assert_eq!(compact_count(count), text);
        }
        for (id, name) in [
            ("claude-opus-5-6", "Opus 5.6"),
            ("claude-haiku-4-5-20251001", "Haiku 4.5"),
            ("gpt-5.6-sol", "GPT-5.6 Sol"),
            ("deepseek-v4", "deepseek-v4"),
        ] {
            assert_eq!(model_name(id), name);
        }
    }

    #[test]
    fn activity_shows_today_the_week_and_moves_on_at_midnight() {
        let now = at("2026-12-19T12:00:00Z");
        let mut activity = sample_activity(now);
        let today = activity.day;
        let view = build_activity_view(Some(&activity), today);
        assert!(view.known && view.both);
        assert_eq!(view.written.as_str(), "286K");
        assert_eq!(view.bars.row_count(), ACTIVITY_DAYS);
        let bar = view.bars.row_data(6).unwrap();
        assert!(bar.today);
        assert_eq!(bar.label.as_str(), "Today");
        assert!((view.bars.row_data(5).unwrap().claude - 646.0 / 688.0).abs() < 1e-6);
        assert_eq!(view.models.row_data(0).unwrap().name.as_str(), "Opus 5.6");
        assert_eq!(view.models.row_data(0).unwrap().pct.as_str(), "50%");

        // Nothing new from the PC since yesterday.
        let tomorrow = today.tomorrow().unwrap();
        let later = build_activity_view(Some(&activity), tomorrow);
        assert_eq!(later.written.as_str(), "0");
        assert_eq!(later.bars.row_data(5).unwrap().value.as_str(), "286K");
        // A PC in a time zone ahead of the phone.
        let ahead = build_activity_view(Some(&activity), today.yesterday().unwrap());
        assert_eq!(ahead.written.as_str(), "286K");

        activity.day = today.saturating_sub(jiff::Span::new().days(30));
        assert!(!build_activity_view(Some(&activity), today).known);
        assert!(!build_activity_view(None, today).known);
    }

    #[test]
    fn helper_figures_stay_when_the_helper_stops_and_a_reset_reads_zero() {
        let now = at("2026-12-19T12:00:00Z");
        let mut focus = UsageFocus::default();
        observe_usages(
            &mut focus,
            &sample_helper_usage(now),
            &SourceState::NoKey,
            now,
        );
        let later = offset(now, 4 * 3600);
        observe_usages(&mut focus, &[], &SourceState::NoKey, later);
        let view = build_usages_view(&focus, &SourceState::NoKey, later);
        assert_eq!(view.featured.len() + view.tiles.len(), 2);
        assert_eq!(view.featured[0].age.as_str(), "4h ago");
        assert_eq!(view.featured[0].hero.pct.as_str(), "0");
        assert_eq!(view.featured[0].hero.reset.as_str(), "Reset");
    }

    #[test]
    fn a_single_monthly_meter_shows_its_reset_date() {
        let now = at("2026-12-19T12:00:00Z");
        let mut focus = UsageFocus::default();
        focus.observe(&sample_month(now), now);
        let view = build_usages_view(&focus, &SourceState::NoKey, now);
        let codex = &view.featured[0];
        assert_eq!(codex.hero.label.as_str(), "Monthly");
        assert_eq!(codex.rest.row_count(), 0);
        assert!(codex.hero.warn);
        assert!(
            codex.hero.reset.starts_with("Resets Jan 17"),
            "{}",
            codex.hero.reset
        );
    }

    #[test]
    fn opencode_failure_keeps_old_figures_and_a_removed_key_drops_them() {
        let now = at("2026-12-19T12:00:00Z");
        let state = SourceState::Failed(
            "Key rejected".to_owned(),
            Some((go_usage(now), offset(now, -600))),
        );
        let mut focus = UsageFocus::default();
        observe_usages(&mut focus, &[], &state, now);
        let view = build_usages_view(&focus, &state, now);
        assert!(view.featured[0].age.starts_with("Key rejected"));
        observe_usages(&mut focus, &[], &SourceState::NoKey, now);
        assert!(
            build_usages_view(&focus, &SourceState::NoKey, now)
                .featured
                .is_empty()
        );
    }

    #[test]
    fn a_tile_tap_pins_a_provider_and_the_pill_returns_to_auto() {
        use slint::platform::{PointerEventButton, WindowEvent};
        use slint::{LogicalPosition, LogicalSize};

        let ui = crate::test_platform::test_ui();
        ui.window().set_size(LogicalSize::new(800.0, 360.0));
        // Jump to the page; otherwise it is still sliding in.
        ui.invoke_page_jump(4.0);
        let now = at("2026-12-19T12:00:00Z");
        let focus = Rc::new(RefCell::new(sample_focus(now, &[ProviderId::Claude])));
        bind_usages(&ui, &focus, move || now);
        let swipes = Rc::new(std::cell::Cell::new(0));
        let counter = swipes.clone();
        ui.on_pointer_down(move |_, _| counter.set(counter.get() + 1));
        render_usages(&ui, &mut focus.borrow_mut(), &SourceState::NoKey, now);
        slint::platform::update_timers_and_animations();

        let pointer = |kind: u8, x: f32, y: f32| {
            let position = LogicalPosition::new(x, y);
            let button = PointerEventButton::Left;
            ui.window().dispatch_event(match kind {
                0 => WindowEvent::PointerPressed { position, button },
                1 => WindowEvent::PointerMoved { position },
                _ => WindowEvent::PointerReleased { position, button },
            });
        };
        let (x, y) = (ui.get_layout_usage_tile_cx(), ui.get_layout_usage_tile_cy());

        // A drag that starts on a tile is a swipe, not a tap.
        pointer(0, x, y);
        pointer(1, x - 60.0, y);
        pointer(2, x - 60.0, y);
        assert_eq!(swipes.get(), 1, "the press reaches the page swipe");
        assert!(!ui.get_usage_pinned());

        pointer(0, x, y);
        pointer(2, x, y);
        assert!(ui.get_usage_pinned());
        assert_eq!(ui.get_usage_key().as_str(), "codex");

        // The change fades in and settles.
        slint::platform::update_timers_and_animations();
        std::thread::sleep(std::time::Duration::from_millis(450));
        slint::platform::update_timers_and_animations();
        assert_eq!(ui.get_layout_usage_settle(), 1.0);

        let (x, y) = (ui.get_layout_usage_pill_cx(), ui.get_layout_usage_pill_cy());
        pointer(0, x, y);
        pointer(2, x, y);
        assert!(!ui.get_usage_pinned());
        assert_eq!(ui.get_usage_key().as_str(), "claude");
    }

    #[test]
    fn helper_work_prefers_helper_sessions_and_keeps_github_fallback() {
        let now = at("2026-12-19T12:00:00Z");
        let helper = sample_work(now);
        let empty = RemoteSnapshot::default();
        let view = sessions_with_helper(&empty, Some(&helper), now);
        assert_eq!(view.working.as_str(), "2");
        assert_eq!(view.reviews.as_str(), "2");
        assert_eq!(view.sessions.len(), 4);
        assert_eq!(view.github.len(), 4);

        let sessions_only = WorkData {
            sessions: helper.sessions.clone(),
            github: None,
        };
        let fallback = sessions_with_helper(&empty, Some(&sessions_only), now);
        assert_eq!(fallback.sessions.len(), 4);
        assert_eq!(fallback.github_empty.as_str(), "GitHub not connected.");

        let ready = RemoteSnapshot {
            github: SourceState::Ready(
                crate::remote::GithubSnapshot {
                    work: sample_work(now).github.unwrap(),
                    ship: sample_ship(now),
                },
                now,
            ),
            ..RemoteSnapshot::default()
        };
        let merged = sessions_with_helper(&ready, Some(&sessions_only), now);
        assert_eq!(merged.github.len(), 4);
        assert_eq!(merged.github_empty.as_str(), "Nothing waiting on GitHub.");

        let none = sessions_with_helper(&empty, None, now);
        assert_eq!(none.working.as_str(), "\u{2013}");
        assert_eq!(
            none.github_empty.as_str(),
            "Add a GitHub token in Settings."
        );
    }

    #[test]
    fn helper_ship_uses_error_only_when_a_list_is_empty() {
        let now = at("2026-12-19T12:00:00Z");
        let mut data = sample_ship(now);
        data.error = Some("token rejected".to_owned());
        let view = ship_from_helper(&data, now);
        assert_eq!(view.shipped.len(), 4);
        assert_eq!(view.failed.len(), 2);
        assert_eq!(view.shipped_empty.as_str(), "Nothing merged lately.");
        assert_eq!(view.failed_empty.as_str(), "All green.");

        let empty = ShipData {
            error: Some("token rejected".to_owned()),
            ..ShipData::default()
        };
        let view = ship_from_helper(&empty, now);
        assert_eq!(view.shipped_empty.as_str(), "token rejected");
        assert_eq!(view.failed_empty.as_str(), "token rejected");
        assert_eq!(view.merged_today.as_str(), "0");
        assert_eq!(view.failed_runs.as_str(), "0");
    }

    #[test]
    fn github_snapshot_drives_sessions_and_ship() {
        use crate::remote::GithubSnapshot;
        let now = at("2026-12-19T12:00:00Z");
        let empty = RemoteSnapshot::default();
        assert_eq!(
            sessions_from_remote(&empty, now).github_empty.as_str(),
            "Add a GitHub token in Settings."
        );
        assert_eq!(
            ship_from_remote(&empty, now).shipped_empty.as_str(),
            "Add a GitHub token in Settings."
        );
        let work = sample_work(now).github.unwrap();
        let snap = GithubSnapshot {
            work,
            ship: sample_ship(now),
        };
        let ready = RemoteSnapshot {
            github: SourceState::Ready(snap.clone(), now),
            ..RemoteSnapshot::default()
        };
        let sessions = sessions_from_remote(&ready, now);
        assert_eq!(sessions.reviews.as_str(), "2");
        assert_eq!(sessions.github.len(), 4);
        let ship = ship_from_remote(&ready, now);
        assert_eq!(ship.failed_runs.as_str(), "2");
        let failed = RemoteSnapshot {
            github: SourceState::Failed("Token rejected".to_owned(), None),
            ..RemoteSnapshot::default()
        };
        assert_eq!(
            sessions_from_remote(&failed, now).github_empty.as_str(),
            "Token rejected"
        );
        assert_eq!(
            ship_from_remote(&failed, now).failed_empty.as_str(),
            "Token rejected"
        );
    }
}
