//! One event type shared by every calendar provider, plus merging rules.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// The lowest allowed imaginary instant accepted by time ranges.
pub const MAX_RANGE_DAYS: i64 = 3660;

/// Which service owns an account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    /// Google accounts read through Android's system calendar.
    Device,
    /// Outlook.com and Microsoft 365 through Microsoft Graph.
    Microsoft,
    /// iCloud, Nextcloud, Fastmail and other CalDAV servers.
    CalDav,
    /// A read-only ICS link kept as a fallback.
    Ics,
}

impl ProviderKind {
    /// Human-readable provider name for account screens.
    pub fn label(self) -> &'static str {
        match self {
            Self::Device => "System calendar",
            Self::Microsoft => "Microsoft",
            Self::CalDav => "CalDAV",
            Self::Ics => "ICS link",
        }
    }
}

/// Attendance state of one event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventStatus {
    /// Accepted or no explicit response.
    #[default]
    Accepted,
    /// Tentatively accepted.
    Tentative,
    /// The owner declined the invitation.
    Declined,
    /// The organiser cancelled the event.
    Cancelled,
}

impl EventStatus {
    /// True when the event should not appear on any page.
    pub fn is_hidden(self) -> bool {
        matches!(self, Self::Declined | Self::Cancelled)
    }
}

/// A calendar event normalised from every provider.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    /// iCalendar UID when available, otherwise the provider event id.
    pub uid: String,
    /// Account that supplied the event.
    pub account_id: String,
    /// Calendar inside the account.
    pub calendar_id: String,
    /// Event title as shown to the user.
    pub title: String,
    /// Start instant in UTC.
    pub start: Timestamp,
    /// End instant in UTC. All-day events end at midnight after their last day.
    pub end: Timestamp,
    /// True for date-only events.
    pub all_day: bool,
    /// Room or place text, when present.
    pub location: Option<String>,
    /// Video-meeting URL, when one can be found.
    pub meeting_link: Option<String>,
    /// Acceptance or cancellation state.
    pub status: EventStatus,
}

impl Event {
    /// True when the event overlaps `[start, end)`.
    pub fn overlaps(&self, start: Timestamp, end: Timestamp) -> bool {
        self.start < end && self.end > start
    }

    /// True when the event may be shown to the user.
    pub fn is_visible(&self) -> bool {
        !self.status.is_hidden()
    }
}

/// A bounded half-open time window in UTC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeRange {
    /// Inclusive start.
    pub start: Timestamp,
    /// Exclusive end.
    pub end: Timestamp,
}

impl TimeRange {
    /// Builds a range and refuses an inverted or excessively long window.
    pub fn new(start: Timestamp, end: Timestamp) -> Result<Self, TimeRangeError> {
        if end <= start {
            return Err(TimeRangeError::Empty);
        }
        let seconds = end.as_second().saturating_sub(start.as_second());
        if seconds > MAX_RANGE_DAYS * 86_400 {
            return Err(TimeRangeError::TooLong);
        }
        Ok(Self { start, end })
    }

    /// True when an event with `[start, end)` touches this window.
    pub fn overlaps(&self, start: Timestamp, end: Timestamp) -> bool {
        start < self.end && end > self.start
    }
}

/// Why a time window was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TimeRangeError {
    /// End is not after start.
    #[error("time range is empty")]
    Empty,
    /// The window spans more than ten years.
    #[error("time range is too long")]
    TooLong,
}

/// Calendar metadata returned by a provider.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarInfo {
    /// Provider calendar id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// `#rrggbb` colour when the provider gives one.
    pub color: Option<String>,
}

/// Per-calendar visibility and colour choices.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarPref {
    /// Provider calendar id.
    pub calendar_id: String,
    /// Display name cached for settings without a network request.
    pub name: String,
    /// User-selected `#rrggbb` colour, if any.
    pub color: Option<String>,
    /// Hide every event from this calendar.
    pub hidden: bool,
    /// Exclude events from Home's next-meeting tile.
    pub include_on_home: bool,
}

impl CalendarPref {
    /// Makes a visible, coloured calendar included on Home by default.
    pub fn visible(calendar: CalendarInfo) -> Self {
        Self {
            calendar_id: calendar.id,
            name: calendar.name,
            color: calendar.color,
            hidden: false,
            include_on_home: true,
        }
    }
}

/// Removes hidden, declined and cancelled events and deduplicates meetings shared by two accounts.
pub fn merge_events(events: &[Event], calendars: &[CalendarPref]) -> Vec<Event> {
    let mut kept: Vec<Event> = Vec::new();
    for event in events {
        if !event.is_visible() {
            continue;
        }
        if let Some(pref) = calendars
            .iter()
            .find(|pref| pref.calendar_id == event.calendar_id && (pref.hidden))
            && pref.hidden
        {
            continue;
        }
        if let Some(existing) = kept
            .iter_mut()
            .find(|existing| existing.uid == event.uid && existing.start == event.start)
        {
            if prefer_event(event, existing) {
                *existing = event.clone();
            }
            continue;
        }
        kept.push(event.clone());
    }
    kept.sort_by(|left, right| {
        left.start
            .cmp(&right.start)
            .then_with(|| left.end.cmp(&right.end))
            .then_with(|| left.title.cmp(&right.title))
            .then_with(|| left.account_id.cmp(&right.account_id))
    });
    kept
}

fn prefer_event(candidate: &Event, existing: &Event) -> bool {
    let rank = |status: EventStatus| match status {
        EventStatus::Accepted => 0,
        EventStatus::Tentative => 1,
        EventStatus::Declined => 2,
        EventStatus::Cancelled => 3,
    };
    let candidate_rank = rank(candidate.status);
    let existing_rank = rank(existing.status);
    if candidate_rank != existing_rank {
        return candidate_rank < existing_rank;
    }
    let score = |event: &Event| {
        usize::from(event.meeting_link.is_some()) * 2 + usize::from(event.location.is_some())
    };
    score(candidate) > score(existing)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn event(uid: &str, account: &str, start: &str, status: EventStatus) -> Event {
        Event {
            uid: uid.to_owned(),
            account_id: account.to_owned(),
            calendar_id: "work".to_owned(),
            title: format!("Meeting {uid}"),
            start: at(start),
            end: at("2026-12-16T11:00:00Z"),
            all_day: false,
            location: None,
            meeting_link: None,
            status,
        }
    }

    #[test]
    fn range_rejects_inverted_and_huge_windows() {
        let start = at("2026-12-16T10:00:00Z");
        assert_eq!(
            TimeRange::new(start, start).unwrap_err(),
            TimeRangeError::Empty
        );
        let too_long = at("2037-12-16T10:00:01Z");
        assert_eq!(
            TimeRange::new(start, too_long).unwrap_err(),
            TimeRangeError::TooLong
        );
        let range = TimeRange::new(start, at("2026-12-16T11:00:00Z")).unwrap();
        assert!(range.overlaps(start, at("2026-12-16T10:30:00Z")));
    }

    #[test]
    fn merge_filters_declined_cancelled_and_hidden() {
        let events = [
            event("a", "one", "2026-12-16T10:00:00Z", EventStatus::Accepted),
            event("b", "one", "2026-12-16T10:00:00Z", EventStatus::Declined),
            event("c", "one", "2026-12-16T10:00:00Z", EventStatus::Cancelled),
        ];
        let mut hidden = CalendarPref::visible(CalendarInfo {
            id: "hidden".to_owned(),
            name: "Hidden".to_owned(),
            color: None,
        });
        hidden.hidden = true;
        let mut hidden_event = event("d", "one", "2026-12-16T10:00:00Z", EventStatus::Accepted);
        hidden_event.calendar_id = "hidden".to_owned();
        let merged = merge_events(
            &[
                events[0].clone(),
                events[1].clone(),
                events[2].clone(),
                hidden_event.clone(),
            ],
            &[hidden],
        );
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].uid, "a");
        let merged_hidden = merge_events(&[hidden_event], &[]);
        assert_eq!(merged_hidden.len(), 1);
    }

    #[test]
    fn merge_deduplicates_across_accounts_by_uid_and_start() {
        let first = event(
            "shared-uid",
            "personal",
            "2026-12-16T10:00:00Z",
            EventStatus::Tentative,
        );
        let mut second = event(
            "shared-uid",
            "work",
            "2026-12-16T10:00:00Z",
            EventStatus::Accepted,
        );
        second.meeting_link = Some("https://example.test/meet".to_owned());
        let merged = merge_events(&[first, second], &[]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].account_id, "work");
        assert_eq!(merged[0].status, EventStatus::Accepted);
        assert!(merged[0].meeting_link.is_some());
    }

    #[test]
    fn merge_is_sorted_and_independent_of_input_order() {
        let mut later = event("b", "two", "2026-12-16T11:00:00Z", EventStatus::Accepted);
        later.title = "Later".to_owned();
        let mut earlier = event("a", "one", "2026-12-16T09:00:00Z", EventStatus::Accepted);
        earlier.title = "Earlier".to_owned();
        let forward = merge_events(&[later.clone(), earlier.clone()], &[]);
        let reverse = merge_events(&[earlier, later], &[]);
        assert_eq!(forward, reverse);
        assert_eq!(forward[0].title, "Earlier");
        assert_eq!(forward[1].title, "Later");
    }

    #[test]
    fn visible_preference_keeps_the_calendar_colour_and_events() {
        let pref = CalendarPref::visible(CalendarInfo {
            id: "work".to_owned(),
            name: "Work".to_owned(),
            color: Some("#112233".to_owned()),
        });
        assert_eq!(pref.color.as_deref(), Some("#112233"));
        assert!(!pref.hidden);
        assert!(pref.include_on_home);
        let kept = merge_events(
            &[event(
                "a",
                "one",
                "2026-12-16T10:00:00Z",
                EventStatus::Accepted,
            )],
            &[pref],
        );
        assert_eq!(kept.len(), 1);
    }

    #[test]
    fn provider_labels_and_status_visibility() {
        assert_eq!(ProviderKind::Device.label(), "System calendar");
        assert_eq!(ProviderKind::Microsoft.label(), "Microsoft");
        assert_eq!(ProviderKind::CalDav.label(), "CalDAV");
        assert_eq!(ProviderKind::Ics.label(), "ICS link");
        assert_eq!(EventStatus::default(), EventStatus::Accepted);
        assert!(!EventStatus::Accepted.is_hidden());
        assert!(!EventStatus::Tentative.is_hidden());
        assert!(EventStatus::Declined.is_hidden());
        assert!(EventStatus::Cancelled.is_hidden());
    }

    #[test]
    fn event_overlap_is_half_open() {
        let event = event("a", "one", "2026-12-16T10:00:00Z", EventStatus::Accepted);
        assert!(event.overlaps(at("2026-12-16T10:30:00Z"), at("2026-12-16T12:00:00Z")));
        assert!(!event.overlaps(at("2026-12-16T11:00:00Z"), at("2026-12-16T12:00:00Z")));
        assert!(!event.overlaps(at("2026-12-16T09:00:00Z"), at("2026-12-16T10:00:00Z")));
        assert!(event.is_visible());
        let mut declined = event;
        declined.status = EventStatus::Declined;
        assert!(!declined.is_visible());
    }

    #[test]
    fn range_overlap_uses_half_open_bounds() {
        let range = TimeRange::new(at("2026-12-16T10:00:00Z"), at("2026-12-16T11:00:00Z")).unwrap();
        assert!(!range.overlaps(at("2026-12-16T11:00:00Z"), at("2026-12-16T12:00:00Z")));
        assert!(!range.overlaps(at("2026-12-16T09:00:00Z"), at("2026-12-16T10:00:00Z")));
        assert!(range.overlaps(at("2026-12-16T09:00:00Z"), at("2026-12-16T10:00:01Z")));
    }

    #[test]
    fn merge_prefers_the_richer_duplicate_when_status_matches() {
        let plain = event("uid", "one", "2026-12-16T10:00:00Z", EventStatus::Accepted);
        let mut rich = event("uid", "two", "2026-12-16T10:00:00Z", EventStatus::Accepted);
        rich.meeting_link = Some("https://example.test/meet".to_owned());
        let merged = merge_events(&[plain.clone(), rich.clone()], &[]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].account_id, "two");
        // A less complete duplicate does not replace the richer one.
        let merged = merge_events(&[rich, plain], &[]);
        assert_eq!(merged[0].account_id, "two");
        let plain = event("uid", "one", "2026-12-16T10:00:00Z", EventStatus::Accepted);
        let mut located = event("uid", "two", "2026-12-16T10:00:00Z", EventStatus::Accepted);
        located.location = Some("Room 1".to_owned());
        let merged = merge_events(&[plain, located], &[]);
        assert_eq!(merged[0].account_id, "two");
        assert_eq!(merged[0].location.as_deref(), Some("Room 1"));
    }

    #[test]
    fn merge_keeps_distinct_starts_and_orders_ties() {
        let first = event("same", "a", "2026-12-16T10:00:00Z", EventStatus::Accepted);
        let second = event("same", "b", "2026-12-16T11:00:00Z", EventStatus::Accepted);
        let merged = merge_events(&[second, first], &[]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].account_id, "a");
        assert_eq!(merged[1].account_id, "b");
    }
}
