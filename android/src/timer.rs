//! Minute-aligned clock updates, so idle time does not poll every frame.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use glance_core::Timestamp;
use slint::{Timer, TimerMode};

/// Time from an instant to the next whole minute.
pub fn duration_until_next_minute(instant: Timestamp) -> Duration {
    let seconds_in_minute = instant.as_second().rem_euclid(60);
    let nanoseconds = instant.subsec_nanosecond().max(0) as u64;
    let elapsed = (seconds_in_minute as u64) * 1_000_000_000 + nanoseconds;
    let minute = 60 * 1_000_000_000u64;
    let remaining = if elapsed == 0 {
        minute
    } else {
        minute.saturating_sub(elapsed)
    };
    Duration::from_nanos(remaining)
}

/// A single-shot timer that fires on each minute boundary and reschedules itself.
pub struct MinuteTimer {
    timer: Timer,
    callback: RefCell<Box<dyn FnMut()>>,
}

impl MinuteTimer {
    /// Starts the timer; keep the returned handle alive while updates are wanted.
    pub fn start(callback: impl FnMut() + 'static) -> Rc<Self> {
        let timer = Rc::new(Self {
            timer: Timer::default(),
            callback: RefCell::new(Box::new(callback)),
        });
        timer.schedule();
        timer
    }

    /// Stops further updates.
    pub fn stop(&self) {
        self.timer.stop();
    }

    fn schedule(self: &Rc<Self>) {
        let delay = duration_until_next_minute(Timestamp::now());
        let weak = Rc::downgrade(self);
        self.timer.start(TimerMode::SingleShot, delay, move || {
            if let Some(timer) = weak.upgrade() {
                {
                    let mut callback = timer.callback.borrow_mut();
                    (*callback)();
                }
                timer.schedule();
            }
        });
    }
}

impl fmt::Debug for MinuteTimer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MinuteTimer")
            .field("running", &self.timer.running())
            .finish()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn instant(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    #[test]
    fn waits_to_the_next_minute_boundary() {
        assert_eq!(
            duration_until_next_minute(instant("2026-01-15T12:00:00Z")),
            Duration::from_secs(60)
        );
        assert_eq!(
            duration_until_next_minute(instant("2026-01-15T12:07:15.250Z")),
            Duration::from_nanos(44_750_000_000)
        );
        assert_eq!(
            duration_until_next_minute(instant("2026-01-15T12:59:59.5Z")),
            Duration::from_millis(500)
        );
    }

    #[test]
    fn minute_timer_starts_and_stops() {
        let _ui = crate::test_platform::test_ui();
        let timer = MinuteTimer::start(|| {});
        assert!(format!("{timer:?}").contains("running: true"));
        timer.stop();
        assert!(format!("{timer:?}").contains("running: false"));
    }
}
