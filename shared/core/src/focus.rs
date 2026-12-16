//! Focus page model: a Pomodoro timer with 25/5/15 minute modes and today's sessions.
//!
//! All time is passed in as milliseconds since the Unix epoch. The timer never reads
//! the system clock itself, so it can be tested with fixed instants and so both the
//! Android and iOS pages share exactly the same rules.

use jiff::Timestamp;
use jiff::tz::TimeZone;

/// Length of one focus session in minutes.
pub const FOCUS_MINUTES: u32 = 25;
/// Length of a short break in minutes.
pub const SHORT_BREAK_MINUTES: u32 = 5;
/// Length of a long break in minutes.
pub const LONG_BREAK_MINUTES: u32 = 15;
/// A long break follows every fourth completed focus session.
pub const ROUND_LENGTH: u32 = 4;

/// One of the three Pomodoro modes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FocusMode {
    /// A 25 minute focus session.
    #[default]
    Focus,
    /// A 5 minute break.
    ShortBreak,
    /// A 15 minute break after four focus sessions.
    LongBreak,
}

impl FocusMode {
    /// Duration of this mode in minutes.
    pub const fn minutes(self) -> u32 {
        match self {
            Self::Focus => FOCUS_MINUTES,
            Self::ShortBreak => SHORT_BREAK_MINUTES,
            Self::LongBreak => LONG_BREAK_MINUTES,
        }
    }

    /// Duration of this mode in milliseconds.
    pub const fn duration_ms(self) -> i64 {
        self.minutes() as i64 * 60_000
    }

    /// Heading shown on the Focus page.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Focus => "Focus",
            Self::ShortBreak => "Short break",
            Self::LongBreak => "Long break",
        }
    }

    /// Stable key used by the persistent state file.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Focus => "focus",
            Self::ShortBreak => "short",
            Self::LongBreak => "long",
        }
    }

    /// Reads a mode key written by [`FocusMode::key`].
    pub fn from_key(key: &str) -> Option<Self> {
        match key.trim() {
            "focus" => Some(Self::Focus),
            "short" => Some(Self::ShortBreak),
            "long" => Some(Self::LongBreak),
            _ => None,
        }
    }
}

/// A completed focus session kept for today's list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FocusSession {
    /// End of the session, milliseconds since the Unix epoch.
    pub ended_at_ms: i64,
    /// Length credited to the session, in minutes.
    pub minutes: u32,
}

/// Why a running timer stopped after passing its end time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FocusUpdate {
    /// True when the local day changed and today's counters were cleared.
    pub day_changed: bool,
    /// The mode that just finished, if any.
    pub completed: Option<FocusMode>,
}

/// The Focus page timer state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FocusTimer {
    /// Current mode.
    pub mode: FocusMode,
    /// Time left when paused or idle, in milliseconds.
    pub remaining_ms: i64,
    /// Wall-clock end time while running, in milliseconds since the Unix epoch.
    pub end_ms: Option<i64>,
    /// Local day key (`YYYY-MM-DD`) the counters belong to.
    pub day: String,
    /// Focus sessions finished or skipped today.
    pub done_today: u32,
    /// Today's focus sessions, oldest first.
    pub sessions: Vec<FocusSession>,
}

impl FocusTimer {
    /// Starts a fresh 25 minute Focus timer for the given day key.
    pub fn new(day: impl Into<String>) -> Self {
        Self {
            mode: FocusMode::Focus,
            remaining_ms: FocusMode::Focus.duration_ms(),
            end_ms: None,
            day: day.into(),
            done_today: 0,
            sessions: Vec::new(),
        }
    }

    /// Total duration of the current mode in milliseconds.
    pub fn total_ms(&self) -> i64 {
        self.mode.duration_ms()
    }

    /// True while the countdown is running.
    pub const fn is_running(&self) -> bool {
        self.end_ms.is_some()
    }

    /// Time left at `now_ms`, never negative.
    pub fn remaining_ms_at(&self, now_ms: i64) -> i64 {
        match self.end_ms {
            Some(end_ms) => end_ms.saturating_sub(now_ms).max(0),
            None => self.remaining_ms.max(0),
        }
    }

    /// Remaining fraction of the current mode, from 1.0 at the start to 0.0 at the end.
    pub fn progress_at(&self, now_ms: i64) -> f32 {
        let total = self.total_ms();
        if total <= 0 {
            return 0.0;
        }
        (self.remaining_ms_at(now_ms) as f32 / total as f32).clamp(0.0, 1.0)
    }

    /// Status text matched to PhoneBox: `Tap to start`, `Running` or `Paused`.
    pub fn hint_at(&self, now_ms: i64) -> &'static str {
        if self.is_running() {
            "Running"
        } else if self.remaining_ms_at(now_ms) == self.total_ms() {
            "Tap to start"
        } else {
            "Paused"
        }
    }

    /// Button label matched to PhoneBox: `Pause` while running, otherwise `Start`.
    pub fn play_label(&self) -> &'static str {
        if self.is_running() { "Pause" } else { "Start" }
    }

    /// Current round number, 1 to 4.
    pub fn round(&self) -> u32 {
        if self.mode == FocusMode::Focus {
            self.done_today % ROUND_LENGTH + 1
        } else {
            let round = self.done_today % ROUND_LENGTH;
            if round == 0 { ROUND_LENGTH } else { round }
        }
    }

    /// Total focused minutes completed today.
    pub fn total_minutes(&self) -> u32 {
        self.done_today.saturating_mul(FOCUS_MINUTES)
    }

    /// Time left as `MM:SS`, rounding up like PhoneBox.
    pub fn time_text_at(&self, now_ms: i64) -> String {
        let seconds = (self.remaining_ms_at(now_ms).max(0) + 999) / 1_000;
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    }

    /// Today's session summary, e.g. `2 sessions · 50 min today`.
    pub fn total_text(&self) -> String {
        let sessions = self.done_today;
        let suffix = if sessions == 1 { "" } else { "s" };
        format!(
            "{sessions} session{suffix} · {} min today",
            self.total_minutes()
        )
    }

    /// Applies a clock tick: rolls today's counters at midnight and finishes an elapsed timer.
    pub fn update(&mut self, now_ms: i64, today: &str) -> FocusUpdate {
        let mut result = FocusUpdate::default();
        if self.day != today {
            self.day = today.to_owned();
            self.done_today = 0;
            self.sessions.clear();
            result.day_changed = true;
        }
        if self.is_running() && self.remaining_ms_at(now_ms) <= 0 {
            result.completed = Some(self.finish(now_ms));
        }
        result
    }

    /// Starts or pauses the timer, keeping the exact remaining time.
    pub fn toggle(&mut self, now_ms: i64) {
        if self.is_running() {
            self.remaining_ms = self.remaining_ms_at(now_ms);
            self.end_ms = None;
        } else {
            let remaining = self.remaining_ms.clamp(0, self.total_ms());
            self.remaining_ms = remaining;
            self.end_ms = Some(now_ms.saturating_add(remaining));
        }
    }

    /// Restarts the current mode from the beginning without touching today's count.
    pub fn reset(&mut self) {
        self.remaining_ms = self.total_ms();
        self.end_ms = None;
    }

    /// Moves to the next mode. An active focus session is counted and skipped to a break;
    /// a paused or idle focus timer simply switches to the next mode without counting.
    pub fn skip(&mut self, now_ms: i64) {
        if self.mode == FocusMode::Focus && self.is_running() {
            self.record_focus(now_ms);
        }
        let next = self.next_mode();
        self.set_mode(next);
    }

    /// Switches to a mode and resets its countdown.
    pub fn set_mode(&mut self, mode: FocusMode) {
        self.mode = mode;
        self.remaining_ms = mode.duration_ms();
        self.end_ms = None;
    }

    fn next_mode(&self) -> FocusMode {
        if self.mode == FocusMode::Focus {
            if self.done_today > 0 && self.done_today.is_multiple_of(ROUND_LENGTH) {
                FocusMode::LongBreak
            } else {
                FocusMode::ShortBreak
            }
        } else {
            FocusMode::Focus
        }
    }

    fn finish(&mut self, now_ms: i64) -> FocusMode {
        let finished = self.mode;
        if finished == FocusMode::Focus {
            self.record_focus(now_ms);
        }
        let next = self.next_mode();
        self.set_mode(next);
        finished
    }

    fn record_focus(&mut self, now_ms: i64) {
        self.done_today = self.done_today.saturating_add(1);
        self.sessions.push(FocusSession {
            ended_at_ms: now_ms,
            minutes: FOCUS_MINUTES,
        });
    }

    /// Ensures loaded values stay within sensible bounds.
    pub fn normalize(&mut self) {
        let total = self.total_ms();
        self.remaining_ms = self.remaining_ms.clamp(0, total);
        if let Some(end_ms) = self.end_ms
            && self.remaining_ms == 0
        {
            // A running timer with no stored remaining time is invalid; use the full mode.
            self.end_ms = Some(end_ms.saturating_sub(total));
        }
        if self.done_today == 0 {
            self.sessions.clear();
        } else {
            let keep = self.done_today as usize;
            if self.sessions.len() > keep {
                let skip = self.sessions.len() - keep;
                self.sessions.drain(..skip);
            }
        }
    }
}

/// Local calendar day key (`YYYY-MM-DD`) for an instant and IANA zone.
pub fn day_key(instant: Timestamp, zone: &str) -> Option<String> {
    let time_zone = TimeZone::get(zone).ok()?;
    let date = instant.to_zoned_datetime(time_zone).date();
    Some(format!(
        "{:04}-{:02}-{:02}",
        date.year(),
        date.month(),
        date.day()
    ))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const DAY: &str = "2026-12-16";

    fn timer() -> FocusTimer {
        FocusTimer::new(DAY)
    }

    #[test]
    fn new_timer_matches_phonebox_defaults() {
        let timer = timer();
        assert_eq!(timer.mode, FocusMode::Focus);
        assert_eq!(timer.remaining_ms_at(0), 25 * 60_000);
        assert_eq!(timer.time_text_at(0), "25:00");
        assert_eq!(timer.hint_at(0), "Tap to start");
        assert_eq!(timer.play_label(), "Start");
        assert_eq!(timer.round(), 1);
        assert_eq!(timer.total_text(), "0 sessions · 0 min today");
        assert_eq!(timer.progress_at(0), 1.0);
        assert!(!timer.is_running());
    }

    #[test]
    fn toggle_runs_pauses_and_resumes_without_drift() {
        let mut timer = timer();
        timer.toggle(1_000);
        assert!(timer.is_running());
        assert_eq!(timer.hint_at(1_000), "Running");
        assert_eq!(timer.play_label(), "Pause");
        assert_eq!(timer.remaining_ms_at(61_000), (24 * 60_000));
        assert!((timer.progress_at(61_000) - 0.96).abs() < 1e-6);

        timer.toggle(61_000);
        assert!(!timer.is_running());
        assert_eq!(timer.remaining_ms_at(500_000), 1_440_000);
        assert_eq!(timer.hint_at(500_000), "Paused");
        assert_eq!(timer.play_label(), "Start");
        assert_eq!(timer.time_text_at(500_000), "24:00");

        timer.toggle(500_000);
        assert_eq!(timer.remaining_ms_at(510_000), 1_430_000);
    }

    #[test]
    fn update_finishes_focus_and_cycles_modes_with_long_break_every_fourth() {
        let mut timer = timer();
        for round in 1..=4 {
            timer.toggle(0);
            let update = timer.update(25 * 60_000, DAY);
            assert_eq!(update.completed, Some(FocusMode::Focus));
            assert_eq!(timer.done_today, round);
            let expected = if round == 4 {
                FocusMode::LongBreak
            } else {
                FocusMode::ShortBreak
            };
            assert_eq!(timer.mode, expected);
            assert_eq!(timer.round(), round);
            // Finish the break.
            timer.toggle(0);
            let break_minutes = i64::from(timer.mode.minutes()) * 60_000;
            timer.update(break_minutes, DAY);
            assert_eq!(timer.mode, FocusMode::Focus);
            assert_eq!(timer.done_today, round);
            timer.reset();
        }
        assert_eq!(timer.total_text(), "4 sessions · 100 min today");
        assert_eq!(timer.sessions.len(), 4);
    }

    #[test]
    fn skip_counts_only_a_running_focus_session() {
        let mut timer = timer();
        timer.skip(0);
        assert_eq!(timer.mode, FocusMode::ShortBreak);
        assert_eq!(timer.done_today, 0);

        timer.set_mode(FocusMode::Focus);
        timer.toggle(1_000);
        timer.skip(2_000);
        assert_eq!(timer.done_today, 1);
        assert_eq!(timer.sessions.len(), 1);
        assert_eq!(timer.mode, FocusMode::ShortBreak);

        timer.set_mode(FocusMode::Focus);
        timer.toggle(1_000);
        timer.toggle(2_000);
        timer.skip(3_000);
        assert_eq!(timer.done_today, 1);
        assert_eq!(timer.mode, FocusMode::ShortBreak);
    }

    #[test]
    fn reset_keeps_today_count_and_resets_current_mode() {
        let mut timer = timer();
        timer.toggle(0);
        timer.update(25 * 60_000, DAY);
        timer.toggle(0);
        timer.reset();
        assert_eq!(timer.mode, FocusMode::ShortBreak);
        assert_eq!(timer.remaining_ms_at(0), 5 * 60_000);
        assert!(!timer.is_running());
        assert_eq!(timer.done_today, 1);
    }

    #[test]
    fn a_new_day_clears_sessions_and_keeps_the_timer() {
        let mut timer = timer();
        timer.toggle(0);
        timer.update(25 * 60_000, DAY);
        timer.toggle(0);
        let update = timer.update(1_000, "2026-12-17");
        assert!(update.day_changed);
        assert_eq!(update.completed, None);
        assert_eq!(timer.day, "2026-12-17");
        assert_eq!(timer.done_today, 0);
        assert!(timer.sessions.is_empty());
        assert_eq!(timer.mode, FocusMode::ShortBreak);
        assert!(timer.is_running());
    }

    #[test]
    fn day_key_uses_the_requested_zone() {
        let instant: Timestamp = "2026-12-16T18:30:00Z".parse().unwrap();
        assert_eq!(
            day_key(instant, "Asia/Kathmandu").as_deref(),
            Some("2026-12-17")
        );
        assert_eq!(day_key(instant, "UTC").as_deref(), Some("2026-12-16"));
        assert_eq!(day_key(instant, "Mars/Olympus"), None);
    }

    #[test]
    fn mode_keys_round_trip() {
        for mode in [
            FocusMode::Focus,
            FocusMode::ShortBreak,
            FocusMode::LongBreak,
        ] {
            assert_eq!(FocusMode::from_key(mode.key()), Some(mode));
            assert_eq!(mode.duration_ms(), i64::from(mode.minutes()) * 60_000);
        }
        assert_eq!(FocusMode::from_key("other"), None);
    }
}
