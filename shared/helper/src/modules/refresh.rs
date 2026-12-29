//! Sends a polled value when it changes, and again often enough that the
//! phone does not let it expire.

use std::time::Duration;

use serde_json::Value;
use tokio::time::Instant;

/// An unchanged value is sent again after this long. It must be shorter than
/// the TTL of the topics that use it (600 s).
pub(super) const REFRESH_AFTER: Duration = Duration::from_secs(300);

/// Remembers the last published value and when it was sent.
#[derive(Default)]
pub(super) struct ChangeTracker {
    last: Option<(Value, Instant)>,
}

impl ChangeTracker {
    /// The value to publish now, or None when it is missing, or unchanged and
    /// still fresh. A missing value forgets the last one, so the same data is
    /// published again after it comes back.
    pub(super) fn update(&mut self, value: Option<Value>, now: Instant) -> Option<Value> {
        let Some(value) = value else {
            self.last = None;
            return None;
        };
        if let Some((last, sent)) = &self.last
            && *last == value
            && now.saturating_duration_since(*sent) < REFRESH_AFTER
        {
            return None;
        }
        self.last = Some((value.clone(), now));
        Some(value)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn unchanged_values_are_sent_again_only_to_stay_alive() {
        let mut tracker = ChangeTracker::default();
        let start = Instant::now();
        let value = json!({ "at": 1 });
        assert!(tracker.update(None, start).is_none());
        assert_eq!(
            tracker.update(Some(value.clone()), start),
            Some(value.clone())
        );
        let soon = start + REFRESH_AFTER - Duration::from_secs(1);
        assert!(tracker.update(Some(value.clone()), soon).is_none());
        let later = start + REFRESH_AFTER;
        assert!(tracker.update(Some(value.clone()), later).is_some());
        assert!(
            tracker.update(Some(value.clone()), later).is_none(),
            "the clock starts again"
        );
        assert!(tracker.update(Some(json!({ "at": 2 })), later).is_some());
        assert!(tracker.update(None, later).is_none());
        assert!(
            tracker.update(Some(json!({ "at": 2 })), later).is_some(),
            "the same data is published again after a gap"
        );
    }
}
