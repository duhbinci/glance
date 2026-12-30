//! Calendar events, duplicate merging, and page models for the Calendar page and Home.

use std::collections::BTreeMap;

use jiff::civil::Weekday;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};
use thiserror::Error;

use crate::clock::{ClockOptions, format_time};

/// Number of local days shown in the Calendar agenda.
pub const AGENDA_DAYS: i64 = 3;

/// Most agenda rows sent to the UI; the rest are counted in `more_count`.
pub const MAX_AGENDA_ROWS: usize = 5;

/// Provider of a calendar account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Provider {
    /// Accounts on the phone read through Android CalendarContract.
    Google,
    /// iCloud through CalDAV.
    ICloud,
    /// Another CalDAV server.
    CalDav,
    /// A read-only ICS link.
    Ics,
    /// Another account already on the phone's system calendar.
    Phone,
}

impl Provider {
    /// Stable key used in settings and payloads.
    pub fn as_key(self) -> &'static str {
        match self {
            Self::Google => "google",
            Self::ICloud => "icloud",
            Self::CalDav => "caldav",
            Self::Ics => "ics",
            Self::Phone => "phone",
        }
    }

    /// Display name.
    pub fn label(self) -> &'static str {
        match self {
            Self::Google => "Google",
            Self::ICloud => "iCloud",
            Self::CalDav => "CalDAV",
            Self::Ics => "ICS",
            Self::Phone => "Phone calendar",
        }
    }

    /// Parses a stored provider key.
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "google" => Some(Self::Google),
            "icloud" => Some(Self::ICloud),
            "caldav" => Some(Self::CalDav),
            "ics" => Some(Self::Ics),
            "phone" | "system" => Some(Self::Phone),
            _ => None,
        }
    }
}

/// Whether an account's sign-in is usable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SignInState {
    /// Signed in and syncing.
    Connected,
    /// Needs the user to sign in again.
    NeedsSignIn,
    /// Direct sign-in was requested but sync is not wired up yet.
    Pending,
}

impl SignInState {
    /// Stable key used in settings and payloads.
    pub fn as_key(self) -> &'static str {
        match self {
            Self::Connected => "connected",
            Self::NeedsSignIn => "needs_sign_in",
            Self::Pending => "pending",
        }
    }

    /// Parses a stored sign-in key.
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "connected" => Some(Self::Connected),
            "needs_sign_in" | "needs-sign-in" => Some(Self::NeedsSignIn),
            "pending" => Some(Self::Pending),
            _ => None,
        }
    }
}

/// One signed-in calendar account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    /// Unique account id.
    pub id: String,
    /// Provider that owns the account.
    pub provider: Provider,
    /// Short display label; for phone accounts usually the account name or email.
    pub label: String,
    /// Secondary detail such as the system account type.
    pub detail: String,
    /// Current sign-in state.
    pub state: SignInState,
}

/// One calendar that can be hidden, coloured, or left out of Home.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Calendar {
    /// Unique calendar id.
    pub id: String,
    /// Account this calendar belongs to.
    pub account_id: String,
    /// Calendar name.
    pub name: String,
    /// RGB colour, `0xRRGGBB`.
    pub color: u32,
    /// Hidden calendars do not appear on any page.
    pub hidden: bool,
    /// False removes the calendar from Home's next meeting only.
    pub show_in_next_meeting: bool,
}

/// Status of one expanded event instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum EventStatus {
    /// Accepted or normal event.
    Confirmed,
    /// Tentative event; still shown.
    Tentative,
    /// Cancelled event; removed.
    Cancelled,
    /// Declined event; hidden.
    Declined,
}

impl EventStatus {
    /// True when the event should be considered for display.
    pub fn is_visible(self) -> bool {
        matches!(self, Self::Confirmed | Self::Tentative)
    }

    /// Stable key used by the Android bridge.
    pub fn as_key(self) -> &'static str {
        match self {
            Self::Confirmed => "confirmed",
            Self::Tentative => "tentative",
            Self::Cancelled => "cancelled",
            Self::Declined => "declined",
        }
    }

    /// Parses a bridge status key.
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "confirmed" => Some(Self::Confirmed),
            "tentative" => Some(Self::Tentative),
            "cancelled" | "canceled" => Some(Self::Cancelled),
            "declined" => Some(Self::Declined),
            _ => None,
        }
    }
}

/// The one event type produced by every calendar provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalendarEvent {
    /// iCalendar UID; duplicates across accounts share UID and start time.
    pub uid: String,
    /// Account that owns the event.
    pub account_id: String,
    /// Calendar that owns the event.
    pub calendar_id: String,
    /// Event title.
    pub title: String,
    /// Start instant.
    pub start: Timestamp,
    /// End instant.
    pub end: Timestamp,
    /// True for an all-day event.
    pub all_day: bool,
    /// Location text, empty when absent.
    pub location: String,
    /// Meeting URL, empty when absent.
    pub meeting_link: String,
    /// Event status.
    pub status: EventStatus,
}

/// Errors while building calendar page models.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum CalendarError {
    /// The zone name was not found in the time zone database.
    #[error("unknown time zone: {zone}")]
    UnknownZone { zone: String },
    /// A date calculation moved outside the supported range.
    #[error("the calendar time is out of range")]
    TimeOutOfRange,
}

fn load_zone(zone: &str) -> Result<TimeZone, CalendarError> {
    TimeZone::get(zone).map_err(|_| CalendarError::UnknownZone {
        zone: zone.to_owned(),
    })
}

fn calendar_sort(a: &CalendarEvent, b: &CalendarEvent) -> std::cmp::Ordering {
    a.start
        .cmp(&b.start)
        .then_with(|| a.end.cmp(&b.end))
        .then_with(|| a.all_day.cmp(&b.all_day))
        .then_with(|| a.uid.cmp(&b.uid))
        .then_with(|| a.account_id.cmp(&b.account_id))
        .then_with(|| a.calendar_id.cmp(&b.calendar_id))
        .then_with(|| a.title.cmp(&b.title))
        .then_with(|| a.location.cmp(&b.location))
        .then_with(|| a.meeting_link.cmp(&b.meeting_link))
        .then_with(|| a.status.cmp(&b.status))
}

fn merge_fields(target: &mut CalendarEvent, source: &CalendarEvent) {
    if target.title.is_empty() {
        target.title.clone_from(&source.title);
    }
    if target.location.is_empty() {
        target.location.clone_from(&source.location);
    }
    if target.meeting_link.is_empty() {
        target.meeting_link.clone_from(&source.meeting_link);
    }
    if source.end > target.end {
        target.end = source.end;
    }
    if source.status < target.status {
        target.status = source.status;
    }
}

/// Removes cancelled and declined entries and merges duplicates by UID and start time.
///
/// Empty UIDs never merge. Output order is deterministic and independent of input order.
pub fn merge_events(events: &[CalendarEvent]) -> Vec<CalendarEvent> {
    let mut sorted: Vec<&CalendarEvent> = events
        .iter()
        .filter(|event| event.status.is_visible())
        .collect();
    sorted.sort_by(|a, b| calendar_sort(a, b));

    let mut merged: Vec<CalendarEvent> = Vec::with_capacity(sorted.len());
    let mut by_key: BTreeMap<(String, Timestamp), usize> = BTreeMap::new();
    for event in sorted {
        if event.uid.is_empty() {
            merged.push(event.clone());
            continue;
        }
        let key = (event.uid.clone(), event.start);
        if let Some(&index) = by_key.get(&key) {
            if let Some(target) = merged.get_mut(index) {
                merge_fields(target, event);
            }
        } else {
            by_key.insert(key, merged.len());
            merged.push(event.clone());
        }
    }
    merged.sort_by(calendar_sort);
    merged
}

fn prepare_events(
    events: &[CalendarEvent],
    calendars: &[Calendar],
    home_only: bool,
) -> Vec<CalendarEvent> {
    let by_id: BTreeMap<&str, &Calendar> = calendars
        .iter()
        .map(|calendar| (calendar.id.as_str(), calendar))
        .collect();
    let filtered: Vec<CalendarEvent> = events
        .iter()
        .filter(|event| match by_id.get(event.calendar_id.as_str()) {
            Some(calendar) => !calendar.hidden && (!home_only || calendar.show_in_next_meeting),
            None => true,
        })
        .cloned()
        .collect();
    merge_events(&filtered)
}

/// An event with the title to show for it.
pub type TitledEvent = (CalendarEvent, String);

/// Timed events around now: running or starting within `ahead_hours`, and ended within
/// `back_hours`. Each comes with its shown title. All-day events are left out.
pub fn events_around(
    now: Timestamp,
    calendars: &[Calendar],
    events: &[CalendarEvent],
    ahead_hours: i64,
    back_hours: i64,
) -> (Vec<TitledEvent>, Vec<TitledEvent>) {
    let hour_ms = 3_600_000;
    let now_ms = now.as_millisecond();
    prepare_events(events, calendars, true)
        .into_iter()
        .filter(|event| {
            !event.all_day
                && event.start.as_millisecond() <= now_ms + ahead_hours * hour_ms
                && event.end.as_millisecond() >= now_ms - back_hours * hour_ms
        })
        .map(|event| {
            let title = shown_title(&event);
            (event, title)
        })
        .partition(|(event, _)| event.end > now)
}

fn calendar_meta<'a>(calendars: &'a [Calendar], calendar_id: &str) -> (&'a str, u32) {
    calendars
        .iter()
        .find(|calendar| calendar.id == calendar_id)
        .map_or(("Calendar", 0x6b_72_80), |calendar| {
            (calendar.name.as_str(), calendar.color)
        })
}

/// The event's title, or the usual stand-in when it has none.
fn shown_title(event: &CalendarEvent) -> String {
    let title = event.title.trim();
    if title.is_empty() {
        "(No title)"
    } else {
        title
    }
    .to_owned()
}

/// Friendly place text for a meeting: a raw meeting URL becomes `Google Meet`
/// or `Online`, so no page ever shows a long link as the place.
pub fn place_text(location: &str, meeting_link: &str) -> Option<String> {
    let location = location.trim();
    if !location.is_empty() {
        return Some(friendly_place(location));
    }
    let link = meeting_link.trim();
    (!link.is_empty()).then(|| friendly_place(link))
}

fn friendly_place(text: &str) -> String {
    if !looks_like_link(text) {
        return text.to_owned();
    }
    if text.to_ascii_lowercase().contains("meet.google.") {
        "Google Meet".to_owned()
    } else {
        "Online".to_owned()
    }
}

fn looks_like_link(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("www.")
        || lower.starts_with("meet.google.")
        || lower.starts_with("zoom.")
        || lower.starts_with("teams.")
}

fn clock12(local: &jiff::ZonedDateTime) -> String {
    let (time, am_pm) = format_time(
        local.datetime(),
        ClockOptions {
            twelve_hour: true,
            nepali_digits: false,
        },
    );
    if am_pm.is_empty() {
        time
    } else {
        format!("{time} {}", am_pm.to_ascii_uppercase())
    }
}

/// Human duration matching PhoneBox wording: `45 min`, `2 h 15 min`, `1 day 13 h`, `3 days`.
pub fn span_text(seconds: i64) -> String {
    let minutes = (((seconds as f64) / 60.0).round() as i64).max(1);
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
        if mins > 0 {
            format!("{hours} h {mins} min")
        } else {
            format!("{hours} h")
        }
    } else {
        format!("{minutes} min")
    }
}

/// Home's next meeting summary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HomeMeeting {
    /// Event title.
    pub title: String,
    /// PhoneBox line such as `now · until 03:45 PM` or `02:30 PM · in 45 min`.
    pub line: String,
    /// True while the meeting is running.
    pub live: bool,
    /// Start time text, 12-hour.
    pub start_clock: String,
    /// End time text, 12-hour.
    pub end_clock: String,
    /// Location text, empty when absent.
    pub location: String,
    /// Meeting link, empty when absent.
    pub meeting_link: String,
    /// Calendar name.
    pub calendar_name: String,
    /// Calendar RGB colour.
    pub color: u32,
    /// Stable key for the chosen event.
    pub uid: String,
}

fn live_or_upcoming(events: &[CalendarEvent], now: Timestamp) -> Option<(&CalendarEvent, bool)> {
    let live = events
        .iter()
        .filter(|event| !event.all_day && event.start <= now && now < event.end)
        .min_by(|a, b| a.end.cmp(&b.end).then_with(|| calendar_sort(a, b)));
    if let Some(event) = live {
        return Some((event, true));
    }
    events
        .iter()
        .filter(|event| !event.all_day && event.start > now)
        .min_by(|a, b| calendar_sort(a, b))
        .map(|event| (event, false))
}

/// Picks Home's next meeting: live first, otherwise a timed event within the next 24 hours.
pub fn next_meeting(
    now: Timestamp,
    zone: &str,
    calendars: &[Calendar],
    events: &[CalendarEvent],
) -> Result<Option<HomeMeeting>, CalendarError> {
    let time_zone = load_zone(zone)?;
    let prepared = prepare_events(events, calendars, true);
    let horizon = now
        .checked_add(24.hours())
        .map_err(|_| CalendarError::TimeOutOfRange)?;
    let live = prepared
        .iter()
        .filter(|event| !event.all_day && event.start <= now && now < event.end)
        .min_by(|a, b| a.end.cmp(&b.end).then_with(|| calendar_sort(a, b)));
    let upcoming = if live.is_none() {
        prepared
            .iter()
            .filter(|event| !event.all_day && event.start > now && event.start <= horizon)
            .min_by(|a, b| calendar_sort(a, b))
    } else {
        None
    };
    let (event, is_live) = match (live, upcoming) {
        (Some(event), _) => (event, true),
        (None, Some(event)) => (event, false),
        (None, None) => return Ok(None),
    };
    let start_local = event.start.to_zoned_datetime(time_zone.clone());
    let end_local = event.end.to_zoned_datetime(time_zone.clone());
    let start_clock = clock12(&start_local);
    let end_clock = clock12(&end_local);
    let line = if is_live {
        format!("now · until {end_clock}")
    } else {
        let today = now.to_zoned_datetime(time_zone).date();
        let day_difference = today
            .until(start_local.date())
            .map_err(|_| CalendarError::TimeOutOfRange)?
            .get_days();
        if day_difference == 1 {
            format!("Tomorrow {start_clock}")
        } else {
            format!(
                "{start_clock} · in {}",
                span_text(event.start.as_second() - now.as_second())
            )
        }
    };
    let (calendar_name, color) = calendar_meta(calendars, &event.calendar_id);
    Ok(Some(HomeMeeting {
        title: shown_title(event),
        line,
        live: is_live,
        start_clock,
        end_clock,
        location: place_text(&event.location, &event.meeting_link).unwrap_or_default(),
        meeting_link: event.meeting_link.clone(),
        calendar_name: calendar_name.to_owned(),
        color,
        uid: event.uid.clone(),
    }))
}

/// Hero meeting shown on the Calendar page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeroEvent {
    /// True for a meeting in progress.
    pub live: bool,
    /// Start time text, 12-hour.
    pub time: String,
    /// End time text, 12-hour.
    pub end_time: String,
    /// Event title.
    pub title: String,
    /// `in 45 min` for Next or `until 03:45 PM` for Now.
    pub detail: String,
    /// Location text, empty when absent.
    pub location: String,
    /// Meeting link, empty when absent.
    pub meeting_link: String,
    /// Calendar name.
    pub calendar_name: String,
    /// Calendar RGB colour.
    pub color: u32,
    /// Stable key for the chosen event.
    pub uid: String,
}

/// One row in the multi-day agenda.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgendaRow {
    /// Day offset from today: 0, 1 or 2.
    pub day_offset: i32,
    /// `Today`, `Tomorrow` or `Fri 18 Dec`.
    pub day_label: String,
    /// `All day` or `10:00 AM – 11:00 AM`.
    pub time: String,
    /// Event title.
    pub title: String,
    /// Place text, or the calendar name when there is no place.
    pub subtitle: String,
    /// True while the event is running.
    pub live: bool,
    /// Calendar RGB colour.
    pub color: u32,
    /// Stable key for the event.
    pub uid: String,
}

/// Formatted Calendar page model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalendarModel {
    /// Current or next timed meeting; absent when there is none.
    pub hero: Option<HeroEvent>,
    /// Up to [`MAX_AGENDA_ROWS`] agenda rows across today and the next two days.
    pub agenda: Vec<AgendaRow>,
    /// How many agenda rows were left out.
    pub more_count: usize,
    /// Total agenda rows before truncation.
    pub total_agenda_rows: usize,
}

impl CalendarModel {
    /// Builds the hero and multi-day agenda for an instant in the named zone.
    pub fn build(
        now: Timestamp,
        zone: &str,
        calendars: &[Calendar],
        events: &[CalendarEvent],
    ) -> Result<Self, CalendarError> {
        let time_zone = load_zone(zone)?;
        let prepared = prepare_events(events, calendars, false);

        let hero = live_or_upcoming(&prepared, now).map(|(event, is_live)| {
            let start_local = event.start.to_zoned_datetime(time_zone.clone());
            let end_local = event.end.to_zoned_datetime(time_zone.clone());
            let time = clock12(&start_local);
            let end_time = clock12(&end_local);
            let detail = if is_live {
                format!("until {end_time}")
            } else {
                format!(
                    "in {}",
                    span_text(event.start.as_second() - now.as_second())
                )
            };
            let (calendar_name, color) = calendar_meta(calendars, &event.calendar_id);
            HeroEvent {
                live: is_live,
                time,
                end_time,
                title: shown_title(event),
                detail,
                location: place_text(&event.location, &event.meeting_link).unwrap_or_default(),
                meeting_link: event.meeting_link.clone(),
                calendar_name: calendar_name.to_owned(),
                color,
                uid: event.uid.clone(),
            }
        });

        let now_local = now.to_zoned_datetime(time_zone.clone());
        let today = now_local.date();
        let mut all_rows: Vec<AgendaRow> = Vec::new();
        let mut day_date = today;
        for day_offset in 0..AGENDA_DAYS {
            let next_date = day_date
                .tomorrow()
                .map_err(|_| CalendarError::TimeOutOfRange)?;
            let day_start = day_date
                .to_zoned_datetime(time_zone.clone())
                .map_err(|_| CalendarError::TimeOutOfRange)?
                .timestamp();
            let day_end = next_date
                .to_zoned_datetime(time_zone.clone())
                .map_err(|_| CalendarError::TimeOutOfRange)?
                .timestamp();
            let day_label = match day_offset {
                0 => "Today".to_owned(),
                1 => "Tomorrow".to_owned(),
                _ => format!(
                    "{} {} {}",
                    weekday_short(day_date.weekday()),
                    day_date.day(),
                    month_short(day_date.month())
                ),
            };
            let mut day_rows: Vec<(CalendarEvent, AgendaRow)> = Vec::new();
            for event in &prepared {
                if event.end <= now {
                    continue;
                }
                if event.start < day_end && event.end > day_start {
                    let start_local = event.start.to_zoned_datetime(time_zone.clone());
                    let end_local = event.end.to_zoned_datetime(time_zone.clone());
                    let time = if event.all_day {
                        "All day".to_owned()
                    } else {
                        format!("{} – {}", clock12(&start_local), clock12(&end_local))
                    };
                    let (calendar_name, color) = calendar_meta(calendars, &event.calendar_id);
                    let subtitle = match place_text(&event.location, &event.meeting_link) {
                        Some(place) => place,
                        None => calendar_name.to_owned(),
                    };
                    day_rows.push((
                        event.clone(),
                        AgendaRow {
                            day_offset: i32::try_from(day_offset).unwrap_or(i32::MAX),
                            day_label: day_label.clone(),
                            time,
                            title: shown_title(event),
                            subtitle,
                            live: day_offset == 0
                                && !event.all_day
                                && event.start <= now
                                && now < event.end,
                            color,
                            uid: event.uid.clone(),
                        },
                    ));
                }
            }
            day_rows.sort_by(|(left_event, left_row), (right_event, right_row)| {
                right_event
                    .all_day
                    .cmp(&left_event.all_day)
                    .then_with(|| calendar_sort(left_event, right_event))
                    .then_with(|| left_row.title.cmp(&right_row.title))
            });
            all_rows.extend(day_rows.into_iter().map(|(_, row)| row));
            day_date = next_date;
        }

        let total_agenda_rows = all_rows.len();
        let more_count = total_agenda_rows.saturating_sub(MAX_AGENDA_ROWS);
        all_rows.truncate(MAX_AGENDA_ROWS);
        Ok(Self {
            hero,
            agenda: all_rows,
            more_count,
            total_agenda_rows,
        })
    }
}

fn weekday_short(weekday: Weekday) -> &'static str {
    match weekday {
        Weekday::Monday => "Mon",
        Weekday::Tuesday => "Tue",
        Weekday::Wednesday => "Wed",
        Weekday::Thursday => "Thu",
        Weekday::Friday => "Fri",
        Weekday::Saturday => "Sat",
        Weekday::Sunday => "Sun",
    }
}

fn month_short(month: i8) -> &'static str {
    match month {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        _ => "Dec",
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn instant(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn account(id: &str, provider: Provider) -> Account {
        Account {
            id: id.to_owned(),
            provider,
            label: id.to_owned(),
            detail: String::new(),
            state: SignInState::Connected,
        }
    }

    fn calendar(id: &str, account_id: &str, color: u32) -> Calendar {
        Calendar {
            id: id.to_owned(),
            account_id: account_id.to_owned(),
            name: format!("Calendar {id}"),
            color,
            hidden: false,
            show_in_next_meeting: true,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn event(uid: &str, calendar_id: &str, title: &str, start: &str, end: &str) -> CalendarEvent {
        CalendarEvent {
            uid: uid.to_owned(),
            account_id: "account-a".to_owned(),
            calendar_id: calendar_id.to_owned(),
            title: title.to_owned(),
            start: instant(start),
            end: instant(end),
            all_day: false,
            location: String::new(),
            meeting_link: String::new(),
            status: EventStatus::Confirmed,
        }
    }

    #[test]
    fn duplicates_merge_by_uid_and_start_regardless_of_order() {
        let first = CalendarEvent {
            location: "Room 1".to_owned(),
            ..event(
                "uid-1",
                "cal-a",
                "Design review",
                "2026-12-16T10:00:00Z",
                "2026-12-16T11:00:00Z",
            )
        };
        let second = CalendarEvent {
            title: "Other title".to_owned(),
            meeting_link: "https://example.invalid/meet".to_owned(),
            account_id: "account-b".to_owned(),
            ..event(
                "uid-1",
                "cal-b",
                "Design review",
                "2026-12-16T10:00:00Z",
                "2026-12-16T11:30:00Z",
            )
        };
        let forward = merge_events(&[first.clone(), second.clone()]);
        let mut reverse = merge_events(&[second, first]);
        assert_eq!(forward.len(), 1);
        assert_eq!(forward, reverse);
        let merged = reverse.pop().unwrap();
        assert_eq!(merged.title, "Design review");
        assert_eq!(merged.location, "Room 1");
        assert_eq!(merged.meeting_link, "https://example.invalid/meet");
        assert_eq!(merged.end, instant("2026-12-16T11:30:00Z"));
    }

    #[test]
    fn cancelled_declined_and_empty_uids() {
        let mut cancelled = event(
            "uid-c",
            "cal-a",
            "Cancelled",
            "2026-12-16T10:00:00Z",
            "2026-12-16T11:00:00Z",
        );
        cancelled.status = EventStatus::Cancelled;
        let mut declined = event(
            "uid-d",
            "cal-a",
            "Declined",
            "2026-12-16T11:00:00Z",
            "2026-12-16T12:00:00Z",
        );
        declined.status = EventStatus::Declined;
        let first_empty = event(
            "",
            "cal-a",
            "No UID",
            "2026-12-16T12:00:00Z",
            "2026-12-16T13:00:00Z",
        );
        let second_empty = event(
            "",
            "cal-a",
            "No UID",
            "2026-12-16T12:00:00Z",
            "2026-12-16T13:00:00Z",
        );
        let merged = merge_events(&[cancelled, declined, first_empty, second_empty]);
        assert_eq!(merged.len(), 2);
        assert!(merged.iter().all(|item| item.uid.is_empty()));
    }

    #[test]
    fn hidden_calendar_and_home_filter() {
        let mut hidden = calendar("hidden", "account-a", 0x11_22_33);
        hidden.hidden = true;
        let mut no_home = calendar("no-home", "account-a", 0x44_55_66);
        no_home.show_in_next_meeting = false;
        let calendars = [
            calendar("visible", "account-a", 0xaa_bb_cc),
            hidden,
            no_home,
        ];
        let events = vec![
            event(
                "uid-hidden",
                "hidden",
                "Hidden event",
                "2026-12-16T10:00:00Z",
                "2026-12-16T11:00:00Z",
            ),
            event(
                "uid-home",
                "no-home",
                "No home event",
                "2026-12-16T11:00:00Z",
                "2026-12-16T12:00:00Z",
            ),
            event(
                "uid-visible",
                "visible",
                "Visible event",
                "2026-12-16T12:00:00Z",
                "2026-12-16T13:00:00Z",
            ),
        ];
        let now = instant("2026-12-16T09:00:00Z");
        let model = CalendarModel::build(now, "UTC", &calendars, &events).unwrap();
        assert_eq!(model.agenda.len(), 2);
        assert_eq!(model.hero.unwrap().title, "No home event");

        let home = next_meeting(now, "UTC", &calendars, &events)
            .unwrap()
            .unwrap();
        assert_eq!(home.title, "Visible event");
        assert_eq!(home.line, "12:00 PM · in 3 h");
    }

    #[test]
    fn hero_is_now_for_live_meeting_and_next_for_future() {
        let calendars = [calendar("cal-a", "account-a", 0x11_22_33)];
        let events = [
            event(
                "uid-live",
                "cal-a",
                "Standup",
                "2026-12-16T09:30:00Z",
                "2026-12-16T10:15:00Z",
            ),
            event(
                "uid-next",
                "cal-a",
                "Planning",
                "2026-12-16T11:00:00Z",
                "2026-12-16T12:00:00Z",
            ),
        ];
        let now = instant("2026-12-16T10:00:00Z");
        let model = CalendarModel::build(now, "UTC", &calendars, &events).unwrap();
        let hero = model.hero.unwrap();
        assert!(hero.live);
        assert_eq!(hero.title, "Standup");
        assert_eq!(hero.time, "09:30 AM");
        assert_eq!(hero.end_time, "10:15 AM");
        assert_eq!(hero.detail, "until 10:15 AM");
        assert_eq!(hero.calendar_name, "Calendar cal-a");

        let after = instant("2026-12-16T10:15:00Z");
        let next = CalendarModel::build(after, "UTC", &calendars, &events)
            .unwrap()
            .hero
            .unwrap();
        assert!(!next.live);
        assert_eq!(next.title, "Planning");
        assert_eq!(next.detail, "in 45 min");

        let home = next_meeting(now, "UTC", &calendars, &events)
            .unwrap()
            .unwrap();
        assert!(home.live);
        assert_eq!(home.line, "now · until 10:15 AM");
    }

    #[test]
    fn agenda_covers_three_days_in_order_and_truncates() {
        let calendars = [calendar("cal-a", "account-a", 0x11_22_33)];
        let mut all_day_start = event(
            "uid-allday",
            "cal-a",
            "Company holiday",
            "2026-12-17T00:00:00Z",
            "2026-12-18T00:00:00Z",
        );
        all_day_start.all_day = true;
        let mut all_day_end = all_day_start.clone();
        all_day_end.end = instant("2026-12-19T00:00:00Z");
        all_day_end.title = "Conference".to_owned();
        all_day_end.uid = "uid-allday2".to_owned();
        let events = vec![
            event(
                "uid-1",
                "cal-a",
                "Today one",
                "2026-12-16T10:00:00Z",
                "2026-12-16T11:00:00Z",
            ),
            event(
                "uid-2",
                "cal-a",
                "Today two",
                "2026-12-16T12:00:00Z",
                "2026-12-16T13:00:00Z",
            ),
            event(
                "uid-3",
                "cal-a",
                "Tomorrow one",
                "2026-12-17T09:00:00Z",
                "2026-12-17T10:00:00Z",
            ),
            event(
                "uid-4",
                "cal-a",
                "Tomorrow two",
                "2026-12-17T11:00:00Z",
                "2026-12-17T12:00:00Z",
            ),
            event(
                "uid-5",
                "cal-a",
                "Day after",
                "2026-12-18T09:00:00Z",
                "2026-12-18T10:00:00Z",
            ),
            all_day_start,
            all_day_end,
            event(
                "uid-old",
                "cal-a",
                "Yesterday",
                "2026-12-15T10:00:00Z",
                "2026-12-15T11:00:00Z",
            ),
        ];
        let now = instant("2026-12-16T09:00:00Z");
        let model = CalendarModel::build(now, "UTC", &calendars, &events).unwrap();
        assert_eq!(model.total_agenda_rows, 8);
        assert_eq!(model.agenda.len(), MAX_AGENDA_ROWS);
        assert_eq!(model.more_count, 3);
        assert_eq!(model.agenda[0].title, "Today one");
        assert_eq!(model.agenda[0].day_label, "Today");
        assert_eq!(model.agenda[0].time, "10:00 AM – 11:00 AM");
        assert_eq!(model.agenda[0].day_offset, 0);
        assert_eq!(model.agenda[2].title, "Company holiday");
        assert_eq!(model.agenda[2].day_label, "Tomorrow");
        assert_eq!(model.agenda[2].time, "All day");
        assert_eq!(model.agenda[2].day_offset, 1);
        assert_eq!(model.agenda[3].title, "Conference");
    }

    #[test]
    fn span_wording_matches_phonebox() {
        assert_eq!(span_text(30), "1 min");
        assert_eq!(span_text(45 * 60), "45 min");
        assert_eq!(span_text(2 * 3600 + 15 * 60), "2 h 15 min");
        assert_eq!(span_text(25 * 3600), "1 day 1 h");
        assert_eq!(span_text(24 * 3600), "1 day");
        assert_eq!(span_text(30 * 3600), "1 day 6 h");
        assert_eq!(span_text(3 * 24 * 3600), "3 days");
    }

    #[test]
    fn unknown_zone_is_an_error() {
        assert_eq!(
            CalendarModel::build(instant("2026-12-16T09:00:00Z"), "Mars/Olympus", &[], &[])
                .unwrap_err(),
            CalendarError::UnknownZone {
                zone: "Mars/Olympus".to_owned()
            }
        );
        assert_eq!(
            next_meeting(instant("2026-12-16T09:00:00Z"), "Mars/Olympus", &[], &[]).unwrap_err(),
            CalendarError::UnknownZone {
                zone: "Mars/Olympus".to_owned()
            }
        );
    }

    #[test]
    fn account_and_status_keys_round_trip() {
        let _ = account("account-a", Provider::Google);
        for provider in [
            Provider::Google,
            Provider::ICloud,
            Provider::CalDav,
            Provider::Ics,
            Provider::Phone,
        ] {
            assert_eq!(Provider::parse(provider.as_key()), Some(provider));
            assert!(!provider.label().is_empty());
        }
        for state in [
            SignInState::Connected,
            SignInState::NeedsSignIn,
            SignInState::Pending,
        ] {
            assert_eq!(SignInState::parse(state.as_key()), Some(state));
        }
        for status in [
            EventStatus::Confirmed,
            EventStatus::Tentative,
            EventStatus::Cancelled,
            EventStatus::Declined,
        ] {
            assert_eq!(EventStatus::parse(status.as_key()), Some(status));
        }
        assert_eq!(
            EventStatus::parse(" Tentative "),
            Some(EventStatus::Tentative)
        );
        assert!(!EventStatus::Cancelled.is_visible());
        assert!(!EventStatus::Declined.is_visible());
    }

    #[test]
    fn colours_reach_home_hero_and_agenda() {
        let mut work = calendar("work", "account-a", 0x11_22_33);
        work.name = "Work".to_owned();
        let mut personal = calendar("personal", "account-b", 0x44_55_66);
        personal.name = "Personal".to_owned();
        personal.show_in_next_meeting = false;
        let calendars = [work, personal];
        let events = [
            event(
                "uid-personal",
                "personal",
                "Personal meeting",
                "2026-12-16T09:00:00Z",
                "2026-12-16T09:45:00Z",
            ),
            event(
                "uid-work",
                "work",
                "Work meeting",
                "2026-12-16T10:00:00Z",
                "2026-12-16T11:00:00Z",
            ),
        ];
        let now = instant("2026-12-16T08:00:00Z");

        // Calendar page: the hero is the next event, whatever its Home choice.
        let model = CalendarModel::build(now, "UTC", &calendars, &events).unwrap();
        let hero = model.hero.unwrap();
        assert_eq!(hero.title, "Personal meeting");
        assert_eq!(hero.calendar_name, "Personal");
        assert_eq!(hero.color, 0x44_55_66);
        assert_eq!(model.agenda[0].color, 0x44_55_66);
        assert_eq!(model.agenda[1].color, 0x11_22_33);

        // Home: the personal calendar is excluded, so the work event wins.
        let home = next_meeting(now, "UTC", &calendars, &events)
            .unwrap()
            .unwrap();
        assert_eq!(home.title, "Work meeting");
        assert_eq!(home.calendar_name, "Work");
        assert_eq!(home.color, 0x11_22_33);
    }

    #[test]
    fn meeting_links_become_friendly_place_names() {
        assert_eq!(place_text("Room 2", "").as_deref(), Some("Room 2"));
        assert_eq!(place_text("  Room 2  ", "").as_deref(), Some("Room 2"));
        assert_eq!(
            place_text("https://meet.google.com/abc-defg-hij", "").as_deref(),
            Some("Google Meet")
        );
        assert_eq!(
            place_text("", "https://meet.google.com/abc-defg-hij").as_deref(),
            Some("Google Meet")
        );
        assert_eq!(
            place_text("www.meet.google.com/abc", "").as_deref(),
            Some("Google Meet")
        );
        assert_eq!(
            place_text("https://zoom.us/j/1", "").as_deref(),
            Some("Online")
        );
        assert_eq!(
            place_text("www.example.com/x", "").as_deref(),
            Some("Online")
        );
        assert_eq!(
            place_text(" ", "https://teams.microsoft.com/x").as_deref(),
            Some("Online")
        );
        assert_eq!(place_text("  ", ""), None);
    }

    #[test]
    fn raw_place_links_never_reach_the_ui() {
        let calendars = [calendar("cal-a", "account-a", 0x11_22_33)];
        let mut meet = event(
            "uid-meet",
            "cal-a",
            "Meet",
            "2026-12-16T10:00:00Z",
            "2026-12-16T11:00:00Z",
        );
        meet.meeting_link = "https://meet.google.com/abc-defg-hij".to_owned();
        let mut room = event(
            "uid-room",
            "cal-a",
            "Room",
            "2026-12-16T12:00:00Z",
            "2026-12-16T13:00:00Z",
        );
        room.location = "https://zoom.us/j/123".to_owned();
        let events = vec![meet, room];
        let now = instant("2026-12-16T09:00:00Z");
        let model = CalendarModel::build(now, "UTC", &calendars, &events).unwrap();
        let hero = model.hero.unwrap();
        assert_eq!(hero.title, "Meet");
        assert_eq!(hero.location, "Google Meet");
        assert_eq!(model.agenda[0].subtitle, "Google Meet");
        assert_eq!(model.agenda[1].subtitle, "Online");
        let home = next_meeting(now, "UTC", &calendars, &events)
            .unwrap()
            .unwrap();
        assert_eq!(home.location, "Google Meet");
    }
}
