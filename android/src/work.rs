//! Views and empty states for the Claude, Sessions and Ship pages.
//!
//! The helper protocol has no Claude usage, AI session or GitHub module yet, so
//! these pages always show an honest empty state. Sample builders are kept for
//! unit tests only and never reach the UI.

use glance_core::Timestamp;
use glance_core::clock::{ClockModel, ClockOptions};
use slint::{ModelRc, SharedString, VecModel};

use crate::GlanceApp;
use crate::sample::HOME_ZONE;
use crate::ui::{ClaudeAccountView, InsightRowData};

/// One Claude usage window: percent used and when it resets.
#[derive(Clone, Debug, PartialEq)]
pub struct ClaudeWindow {
    /// Percent of the window used, 0..=100.
    pub pct: f64,
    /// Reset instant.
    pub resets_at: Timestamp,
}

/// One Claude profile/account reported by the helper.
#[derive(Clone, Debug, PartialEq)]
pub struct ClaudeAccount {
    /// Profile label such as `Personal` or `Work`.
    pub label: String,
    /// When this account's status line was last reported.
    pub at: Timestamp,
    /// Five-hour window, if reported.
    pub five_hour: Option<ClaudeWindow>,
    /// Weekly window, if reported.
    pub weekly: Option<ClaudeWindow>,
}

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
#[derive(Clone, Debug, PartialEq)]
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
#[derive(Clone, Debug, PartialEq)]
pub struct ShipData {
    /// Recently merged PRs.
    pub shipped: Vec<ShippedPullRequest>,
    /// Failed runs in the last 24 hours.
    pub failed: Vec<FailedAction>,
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

#[cfg(test)]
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
    if millis(reset).saturating_sub(millis(now)) > 86_400_000 {
        format!("{weekday} {time}")
    } else {
        time
    }
}

fn when_text(at: Timestamp, now: Timestamp) -> String {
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

fn window_view(
    window: &Option<ClaudeWindow>,
    now: Timestamp,
    include_span: bool,
) -> (String, f32, String) {
    match window {
        None => ("\u{2013}".to_owned(), 0.0, "No data yet".to_owned()),
        Some(window) => {
            let reset_ms = millis(window.resets_at);
            let now_ms = millis(now);
            if reset_ms <= now_ms {
                ("0".to_owned(), 0.0, "Reset".to_owned())
            } else {
                let pct = window.pct.clamp(0.0, 100.0);
                let line = if include_span {
                    format!(
                        "Resets {} · in {}",
                        short_reset(window.resets_at, now),
                        span_text(reset_ms - now_ms)
                    )
                } else {
                    format!("Resets {}", short_reset(window.resets_at, now))
                };
                ((pct.round() as i64).to_string(), (pct / 100.0) as f32, line)
            }
        }
    }
}

/// Converts Claude accounts into Slint-ready columns with ages and reset lines.
pub fn build_claude_view(accounts: &[ClaudeAccount], now: Timestamp) -> Vec<ClaudeAccountView> {
    let visible: Vec<&ClaudeAccount> = accounts.iter().take(3).collect();
    let include_span = visible.len() < 3;
    visible
        .into_iter()
        .map(|account| {
            let age = format!(
                "updated {} ago",
                age_text(millis(now).saturating_sub(millis(account.at)))
            );
            let (five_pct, five_bar, five_reset) =
                window_view(&account.five_hour, now, include_span);
            let (weekly_pct, weekly_bar, weekly_reset) =
                window_view(&account.weekly, now, include_span);
            ClaudeAccountView {
                label: SharedString::from(account.label.as_str()),
                age: SharedString::from(age),
                five_pct: SharedString::from(five_pct),
                five_bar,
                five_reset: SharedString::from(five_reset),
                weekly_pct: SharedString::from(weekly_pct),
                weekly_bar,
                weekly_reset: SharedString::from(weekly_reset),
            }
        })
        .collect()
}

/// Two sample Claude profiles used by the view tests.
#[cfg(test)]
pub fn sample_claude_accounts(now: Timestamp) -> Vec<ClaudeAccount> {
    vec![
        ClaudeAccount {
            label: "Personal".to_owned(),
            at: offset(now, -4 * 60),
            five_hour: Some(ClaudeWindow {
                pct: 38.0,
                resets_at: offset(now, 2 * 3600 + 20 * 60),
            }),
            weekly: Some(ClaudeWindow {
                pct: 61.0,
                resets_at: offset(now, 3 * 86_400 + 4 * 3600),
            }),
        },
        ClaudeAccount {
            label: "Work".to_owned(),
            at: offset(now, -2 * 3600),
            five_hour: Some(ClaudeWindow {
                pct: 82.0,
                resets_at: offset(now, 3600 + 10 * 60),
            }),
            weekly: Some(ClaudeWindow {
                pct: 27.0,
                resets_at: offset(now, 5 * 86_400 + 2 * 3600),
            }),
        },
    ]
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
                format!("{} #{}", pull.repo, pull.number)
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

/// Sample AI sessions and GitHub review queue used by the view tests.
#[cfg(test)]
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
            subtitle: SharedString::from(format!(
                "{} #{} \u{00b7} {} \u{00b7} {}",
                pull.repo,
                pull.number,
                deploy_word(&pull.deploy),
                when_text(pull.at, now)
            )),
        })
        .collect();

    let failed = data
        .failed
        .iter()
        .take(4)
        .map(|run| InsightRowData {
            dot: SharedString::from("failure"),
            title: SharedString::from(run.name.as_str()),
            subtitle: SharedString::from(format!(
                "{} \u{00b7} {} \u{00b7} {}",
                run.repo,
                run.branch,
                when_text(run.at, now)
            )),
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

/// Sample merged PRs and failed Actions runs used by the view tests.
#[cfg(test)]
pub fn sample_ship(now: Timestamp) -> ShipData {
    ShipData {
        shipped: vec![
            ShippedPullRequest {
                title: "Add Claude usage page".to_owned(),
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

/// Applies Claude, Sessions and Ship values to the UI.
///
/// There is no helper source for these pages yet, so they show dashes and an
/// empty prompt rather than made-up figures.
pub fn apply_to_ui(ui: &GlanceApp, now: Timestamp, phase: &str, _empty: bool) {
    let accounts: Vec<ClaudeAccountView> = Vec::new();
    ui.set_claude_accounts(ModelRc::new(VecModel::from(accounts)));
    ui.set_claude_empty(SharedString::from("Claude usage is not available yet."));

    let sessions = build_sessions_view(None, now);
    ui.set_sessions_working(sessions.working);
    ui.set_sessions_reviews(sessions.reviews);
    ui.set_sessions_list(ModelRc::new(VecModel::from(sessions.sessions)));
    ui.set_sessions_github(ModelRc::new(VecModel::from(sessions.github)));
    ui.set_sessions_list_empty(sessions.list_empty);
    ui.set_sessions_github_empty(sessions.github_empty);

    let ship = build_ship_view(None, now);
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

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    #[test]
    fn two_claude_accounts_keep_separate_figures_and_ages() {
        let now = at("2026-12-16T12:09:00Z");
        let accounts = sample_claude_accounts(now);
        assert_eq!(accounts.len(), 2);
        let view = build_claude_view(&accounts, now);
        assert_eq!(view.len(), 2);
        assert_eq!(view[0].label.as_str(), "Personal");
        assert_eq!(view[1].label.as_str(), "Work");
        assert_eq!(view[0].five_pct.as_str(), "38");
        assert_eq!(view[1].five_pct.as_str(), "82");
        assert_eq!(view[0].weekly_pct.as_str(), "61");
        assert_eq!(view[1].weekly_pct.as_str(), "27");
        assert_eq!(view[0].age.as_str(), "updated 4 min ago");
        assert_eq!(view[1].age.as_str(), "updated 2 h ago");
        assert!((view[0].five_bar - 0.38).abs() < 1e-4);
        assert!(view[0].five_reset.as_str().starts_with("Resets "));
        assert!(view[0].five_reset.as_str().contains(" \u{00b7} in "));
    }

    #[test]
    fn claude_past_reset_and_missing_window_are_handled() {
        let now = at("2026-12-16T12:09:00Z");
        let account = ClaudeAccount {
            label: "Work".to_owned(),
            at: offset(now, -3 * 3600),
            five_hour: Some(ClaudeWindow {
                pct: 91.0,
                resets_at: offset(now, -60),
            }),
            weekly: None,
        };
        let view = build_claude_view(&[account], now);
        assert_eq!(view[0].five_pct.as_str(), "0");
        assert_eq!(view[0].five_bar, 0.0);
        assert_eq!(view[0].five_reset.as_str(), "Reset");
        assert_eq!(view[0].weekly_pct.as_str(), "\u{2013}");
        assert_eq!(view[0].weekly_reset.as_str(), "No data yet");
    }

    #[test]
    fn claude_three_accounts_slice_and_hide_span_in_reset_line() {
        let now = at("2026-12-16T12:09:00Z");
        let accounts: Vec<ClaudeAccount> = (0..4)
            .map(|index| ClaudeAccount {
                label: format!("Account {index}"),
                at: now,
                five_hour: Some(ClaudeWindow {
                    pct: 10.0 * index as f64,
                    resets_at: offset(now, 3600),
                }),
                weekly: None,
            })
            .collect();
        let view = build_claude_view(&accounts, now);
        assert_eq!(view.len(), 3);
        assert_eq!(view[2].label.as_str(), "Account 2");
        assert!(!view[2].five_reset.as_str().contains(" \u{00b7} in "));
        assert!(view[2].five_reset.as_str().starts_with("Resets "));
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
        assert_eq!(view.shipped[0].title.as_str(), "Add Claude usage page");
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
    }
}
