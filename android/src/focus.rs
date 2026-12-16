//! Focus page persistence and Slint view model.

use std::fs;
use std::path::Path;

use glance_core::Timestamp;
use glance_core::clock::{ClockModel, ClockOptions};
use glance_core::focus::{FocusMode, FocusTimer};
use slint::SharedString;

use crate::storage::write_atomic;
use crate::ui::FocusSessionRow;

const STORE_HEADER: &str = "glance-focus-v1";

/// Slint-ready values for the Focus page.
#[derive(Clone, Debug, PartialEq)]
pub struct FocusView {
    pub time: SharedString,
    pub hint: SharedString,
    pub mode: SharedString,
    pub round: SharedString,
    pub total: SharedString,
    pub play: SharedString,
    pub progress: f32,
    pub sessions: Vec<FocusSessionRow>,
}

/// Loads the saved timer or starts a fresh 25 minute Focus session.
pub fn load_timer(path: Option<&Path>, today: &str) -> FocusTimer {
    let Some(path) = path else {
        return FocusTimer::new(today);
    };
    match fs::read_to_string(path) {
        Ok(text) => match parse_state(&text, today) {
            Some(mut timer) => {
                timer.normalize();
                timer
            }
            None => FocusTimer::new(today),
        },
        Err(_) => FocusTimer::new(today),
    }
}

/// Saves the timer when a data directory is available. Errors are logged, never fatal.
pub fn save_timer(path: Option<&Path>, timer: &FocusTimer) {
    let Some(path) = path else {
        return;
    };
    if let Err(error) = write_atomic(path, &serialize_state(timer)) {
        eprintln!("Glance: could not save focus timer: {error}");
    }
}

/// Serializes the timer in the local state file format.
pub fn serialize_state(timer: &FocusTimer) -> String {
    let mut text = String::from(STORE_HEADER);
    text.push('\n');
    text.push_str(&format!("mode={}\n", timer.mode.key()));
    text.push_str(&format!("remaining_ms={}\n", timer.remaining_ms));
    match timer.end_ms {
        Some(end_ms) => text.push_str(&format!("end_ms={end_ms}\n")),
        None => text.push_str("end_ms=\n"),
    }
    text.push_str(&format!("day={}\n", timer.day));
    text.push_str(&format!("done={}\n", timer.done_today));
    for session in &timer.sessions {
        text.push_str(&format!(
            "session={},{}\n",
            session.ended_at_ms, session.minutes
        ));
    }
    text
}

/// Parses the local state file; returns `None` when the header or mode is wrong.
pub fn parse_state(text: &str, today: &str) -> Option<FocusTimer> {
    let mut lines = text.lines();
    let header = lines.next()?.trim();
    if header != STORE_HEADER {
        return None;
    }
    let mut mode = None;
    let mut remaining_ms = None;
    let mut end_ms = None;
    let mut day = None;
    let mut done_today = None;
    let mut sessions = Vec::new();
    for line in lines {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "mode" => mode = FocusMode::from_key(value),
            "remaining_ms" => remaining_ms = value.parse::<i64>().ok(),
            "end_ms" => {
                end_ms = if value.is_empty() {
                    Some(None)
                } else {
                    value
                        .parse::<i64>()
                        .ok()
                        .filter(|value| *value >= 0)
                        .map(Some)
                };
            }
            "day" => {
                if !value.is_empty() {
                    day = Some(value.to_owned());
                }
            }
            "done" => done_today = value.parse::<u32>().ok(),
            "session" => {
                if let Some((ended, minutes)) = value.split_once(',')
                    && let (Ok(ended_at_ms), Ok(minutes)) =
                        (ended.trim().parse::<i64>(), minutes.trim().parse::<u32>())
                    && ended_at_ms >= 0
                {
                    sessions.push(glance_core::focus::FocusSession {
                        ended_at_ms,
                        minutes,
                    });
                }
            }
            _ => {}
        }
    }
    let mode = mode?;
    let remaining_ms = remaining_ms?;
    let mut timer = FocusTimer {
        mode,
        remaining_ms,
        end_ms: end_ms.flatten(),
        day: day.unwrap_or_else(|| today.to_owned()),
        done_today: done_today.unwrap_or(0),
        sessions,
    };
    timer.normalize();
    Some(timer)
}

fn format_session_time(ended_at_ms: i64, zone: &str) -> String {
    let Some(instant) = Timestamp::from_millisecond(ended_at_ms).ok() else {
        return String::new();
    };
    match ClockModel::from_instant(
        instant,
        zone,
        ClockOptions {
            twelve_hour: true,
            nepali_digits: false,
        },
    ) {
        Ok(clock) => {
            let suffix = if clock.am_pm.is_empty() {
                String::new()
            } else {
                format!(" {}", clock.am_pm.to_uppercase())
            };
            format!("{}{suffix}", clock.time)
        }
        Err(_) => String::new(),
    }
}

/// Builds all Focus page texts, ring progress and today's session list.
pub fn focus_view(timer: &FocusTimer, now_ms: i64, zone: &str) -> FocusView {
    let sessions = timer
        .sessions
        .iter()
        .rev()
        .take(3)
        .map(|session| {
            let finished = format_session_time(session.ended_at_ms, zone);
            FocusSessionRow {
                title: SharedString::from(format!("Focus · {} min", session.minutes)),
                subtitle: SharedString::from(if finished.is_empty() {
                    "Finished".to_owned()
                } else {
                    format!("Finished {finished}")
                }),
            }
        })
        .collect();
    FocusView {
        time: SharedString::from(timer.time_text_at(now_ms)),
        hint: SharedString::from(timer.hint_at(now_ms)),
        mode: SharedString::from(timer.mode.name()),
        round: SharedString::from(format!("Round {} of 4", timer.round())),
        total: SharedString::from(timer.total_text()),
        play: SharedString::from(timer.play_label()),
        progress: timer.progress_at(now_ms),
        sessions,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use glance_core::focus::FocusSession;

    #[test]
    fn state_round_trips_including_running_end_and_sessions() {
        let mut timer = FocusTimer::new("2026-12-16");
        timer.toggle(1_000);
        timer.update(1_500_000 + 1_000, "2026-12-16");
        timer.sessions.push(FocusSession {
            ended_at_ms: 1_500_000 + 1_000,
            minutes: 25,
        });
        timer.done_today = 2;
        let text = serialize_state(&timer);
        let parsed = parse_state(&text, "2026-12-16").unwrap();
        assert_eq!(parsed.mode, timer.mode);
        assert_eq!(parsed.remaining_ms, timer.remaining_ms);
        assert_eq!(parsed.end_ms, timer.end_ms);
        assert_eq!(parsed.day, timer.day);
        assert_eq!(parsed.done_today, timer.done_today);
        assert_eq!(parsed.sessions, timer.sessions);
    }

    #[test]
    fn invalid_or_foreign_state_falls_back_to_a_fresh_timer() {
        assert!(parse_state("something-else\nmode=focus\n", "2026-12-16").is_none());
        assert!(
            parse_state("glance-focus-v1\nmode=nope\nremaining_ms=1\n", "2026-12-16").is_none()
        );
        assert!(parse_state("glance-focus-v1\nmode=focus\n", "2026-12-16").is_none());
        let directory = std::env::temp_dir().join(format!(
            "glance-focus-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |value| value.as_nanos())
        ));
        let path = directory.join("focus.txt");
        let timer = load_timer(Some(&path), "2026-12-16");
        assert_eq!(timer.mode, FocusMode::Focus);
        assert_eq!(timer.remaining_ms, 25 * 60_000);
    }

    #[test]
    fn saving_and_loading_preserves_a_paused_timer() {
        let directory = std::env::temp_dir().join(format!(
            "glance-focus-save-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |value| value.as_nanos())
        ));
        let path = directory.join("focus.txt");
        let mut timer = FocusTimer::new("2026-12-16");
        timer.toggle(10_000);
        timer.toggle(70_000);
        save_timer(Some(&path), &timer);
        let loaded = load_timer(Some(&path), "2026-12-16");
        assert_eq!(loaded.mode, FocusMode::Focus);
        assert_eq!(loaded.remaining_ms, 24 * 60_000);
        assert!(!loaded.is_running());
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn view_has_phonebox_texts_progress_and_newest_rows() {
        let mut timer = FocusTimer::new("2026-12-16");
        timer.toggle(0);
        timer.update(60_000, "2026-12-16");
        let view = focus_view(&timer, 60_000, "UTC");
        assert_eq!(view.time.as_str(), "24:00");
        assert_eq!(view.hint.as_str(), "Running");
        assert_eq!(view.mode.as_str(), "Focus");
        assert_eq!(view.round.as_str(), "Round 1 of 4");
        assert_eq!(view.play.as_str(), "Pause");
        assert!((view.progress - 0.96).abs() < 1e-6);

        timer.sessions.push(FocusSession {
            ended_at_ms: 1_000,
            minutes: 25,
        });
        timer.sessions.push(FocusSession {
            ended_at_ms: 61_000,
            minutes: 25,
        });
        timer.done_today = 2;
        timer.set_mode(FocusMode::LongBreak);
        let view = focus_view(&timer, 0, "UTC");
        assert_eq!(view.mode.as_str(), "Long break");
        assert_eq!(view.round.as_str(), "Round 2 of 4");
        assert_eq!(view.total.as_str(), "2 sessions · 50 min today");
        assert_eq!(view.sessions.len(), 2);
        assert_eq!(view.sessions[0].title.as_str(), "Focus · 25 min");
        assert!(view.sessions[0].subtitle.as_str().contains("12:01"));
    }
}
