//! iCalendar parser and recurrence expansion for ICS links and CalDAV.

use jiff::civil::{Date, Time};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};
use sha2::{Digest, Sha256};

use crate::error::CalendarError;
use crate::model::{Event, EventStatus, TimeRange};
use crate::recurrence::{MAX_OCCURRENCES, RecurrenceRule, Until, expand_dates, parse_rrule};

/// Largest ICS body accepted.
pub const MAX_ICS_BYTES: usize = 8 * 1024 * 1024;
/// Largest number of VEVENT blocks accepted from one feed.
pub const MAX_VEVENTS: usize = 10_000;
/// Largest number of expanded occurrences returned for one feed.
pub const MAX_TOTAL_EVENTS: usize = 50_000;
const MAX_LINE_CHARS: usize = 1024 * 1024;
const MAX_TEXT_CHARS: usize = 1024;

#[derive(Clone, Debug)]
struct Property {
    name: String,
    params: Vec<(String, String)>,
    value: String,
}

impl Property {
    fn param(&self, name: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

#[derive(Clone, Debug)]
enum When {
    Date(Date),
    DateTime {
        date: Date,
        time: Time,
        zone: Option<String>,
    },
}

impl When {
    fn date(&self) -> Date {
        match self {
            Self::Date(date) => *date,
            Self::DateTime { date, .. } => *date,
        }
    }

    fn to_timestamp(&self) -> Result<Timestamp, CalendarError> {
        match self {
            Self::Date(date) => utc_midnight(*date),
            Self::DateTime { date, time, zone } => {
                let datetime = date.at(
                    time.hour(),
                    time.minute(),
                    time.second(),
                    time.subsec_nanosecond(),
                );
                match zone {
                    Some(name) => {
                        let tz = TimeZone::get(name).map_err(|_| {
                            CalendarError::Parse(format!("unknown time zone: {name}"))
                        })?;
                        Ok(tz
                            .to_zoned_datetime(datetime)
                            .map_err(|_| CalendarError::Parse("invalid local time".to_owned()))?
                            .timestamp())
                    }
                    None => Ok(TimeZone::UTC
                        .to_zoned_datetime(datetime)
                        .map_err(|_| CalendarError::Parse("invalid UTC time".to_owned()))?
                        .timestamp()),
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
struct ParsedDuration {
    seconds: i64,
    days: i64,
}

#[derive(Clone, Debug)]
struct RawEvent {
    uid: Option<String>,
    summary: String,
    location: Option<String>,
    description: String,
    url: Option<String>,
    status: EventStatus,
    start: When,
    end: Option<When>,
    duration: Option<ParsedDuration>,
    recurrence: Option<RecurrenceRule>,
    exdates: Vec<When>,
    rdates: Vec<When>,
    recurrence_id: Option<When>,
}

impl RawEvent {
    fn all_day(&self) -> bool {
        matches!(self.start, When::Date(_))
    }

    fn duration(&self) -> Result<(i64, i64), CalendarError> {
        let all_day = self.all_day();
        if let Some(end) = &self.end {
            if all_day && end.date() == self.start.date() {
                return Ok(if all_day { (0, 1) } else { (3_600, 0) });
            }
            if let (When::Date(start), When::Date(end)) = (&self.start, end) {
                let days = days_between(*start, *end).max(1);
                return Ok((0, days));
            }
            let start = self.start.to_timestamp()?;
            let end = end.to_timestamp()?;
            let seconds = end.as_second().saturating_sub(start.as_second());
            if seconds < 0 {
                return Err(CalendarError::Parse(
                    "event ends before it starts".to_owned(),
                ));
            }
            return Ok((seconds, 0));
        }
        if let Some(duration) = &self.duration {
            if all_day {
                let days = duration.days.max(i64::from(duration.seconds > 0)).max(1);
                return Ok((0, days));
            }
            return Ok((duration.seconds.max(0), 0));
        }
        Ok(if all_day { (0, 1) } else { (3_600, 0) })
    }
}

/// Parses an ICS document and expands occurrences overlapping `window`.
pub fn parse_ics(
    input: &str,
    account_id: &str,
    calendar_id: &str,
    owner_email: Option<&str>,
    window: TimeRange,
) -> Result<Vec<Event>, CalendarError> {
    if input.len() > MAX_ICS_BYTES {
        return Err(CalendarError::TooLarge);
    }
    let properties = unfold(input)?;
    let raw_events = parse_events(&properties, owner_email)?;
    let mut masters = Vec::new();
    let mut overrides = Vec::new();
    for event in raw_events {
        if event.recurrence_id.is_some() {
            overrides.push(event);
        } else {
            masters.push(event);
        }
    }
    let mut output = Vec::new();
    for raw in &masters {
        expand_raw(raw, account_id, calendar_id, window, &mut output)?;
    }
    let mut override_events = Vec::new();
    for raw in &overrides {
        if let Some(recurrence_id) = &raw.recurrence_id {
            let original_start = recurrence_id.to_timestamp()?;
            let uid = raw.uid.as_deref().unwrap_or_default();
            output.retain(|event: &Event| !(event.uid == uid && event.start == original_start));
        }
        let mut single = raw.clone();
        single.recurrence = None;
        single.exdates.clear();
        single.rdates.clear();
        expand_single(
            &single,
            None,
            account_id,
            calendar_id,
            window,
            &mut override_events,
        )?;
    }
    output.extend(override_events);
    output.sort_by(|left, right| {
        left.start
            .cmp(&right.start)
            .then_with(|| left.end.cmp(&right.end))
            .then_with(|| left.title.cmp(&right.title))
    });
    output.dedup_by(|left, right| left.uid == right.uid && left.start == right.start);
    if output.len() > MAX_TOTAL_EVENTS {
        return Err(CalendarError::TooLarge);
    }
    Ok(output)
}

fn unfold(input: &str) -> Result<Vec<String>, CalendarError> {
    let mut lines: Vec<String> = Vec::new();
    for raw in input.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if line.starts_with(' ') || line.starts_with('\t') {
            let Some(previous) = lines.last_mut() else {
                continue;
            };
            if previous.len() + line.len() > MAX_LINE_CHARS {
                return Err(CalendarError::TooLarge);
            }
            previous.push_str(&line[1..]);
        } else {
            if line.len() > MAX_LINE_CHARS {
                return Err(CalendarError::TooLarge);
            }
            lines.push(line.to_owned());
        }
    }
    Ok(lines)
}

fn parse_property(line: &str) -> Option<Property> {
    let colon = find_unquoted(line, ':')?;
    let head = &line[..colon];
    let value = &line[colon + 1..];
    let mut parts = split_unquoted(head, ';');
    let name = parts.next()?.trim().to_ascii_uppercase();
    if name.is_empty() {
        return None;
    }
    let mut params = Vec::new();
    for part in parts {
        if let Some((key, value)) = part.split_once('=') {
            params.push((
                key.trim().to_ascii_uppercase(),
                value.trim().trim_matches('"').to_owned(),
            ));
        }
    }
    Some(Property {
        name,
        params,
        value: value.to_owned(),
    })
}

fn find_unquoted(text: &str, needle: char) -> Option<usize> {
    let mut quoted = false;
    for (index, character) in text.char_indices() {
        if character == '"' {
            quoted = !quoted;
        } else if character == needle && !quoted {
            return Some(index);
        }
    }
    None
}

fn split_unquoted(text: &str, separator: char) -> impl Iterator<Item = &str> {
    let mut chunks = Vec::new();
    let mut quoted = false;
    let mut start = 0;
    for (index, character) in text.char_indices() {
        if character == '"' {
            quoted = !quoted;
        } else if character == separator && !quoted {
            chunks.push(&text[start..index]);
            start = index + character.len_utf8();
        }
    }
    chunks.push(&text[start..]);
    chunks.into_iter()
}

fn parse_events(
    lines: &[String],
    owner_email: Option<&str>,
) -> Result<Vec<RawEvent>, CalendarError> {
    let mut events = Vec::new();
    let mut current: Option<Vec<Property>> = None;
    let mut skip_alarm = false;
    for line in lines {
        let Some(property) = parse_property(line) else {
            continue;
        };
        if property.name == "BEGIN" {
            match property.value.trim().to_ascii_uppercase().as_str() {
                "VEVENT" => {
                    if current.is_some() {
                        return Err(CalendarError::Parse(
                            "nested VEVENT is not supported".to_owned(),
                        ));
                    }
                    if events.len() >= MAX_VEVENTS {
                        return Err(CalendarError::TooLarge);
                    }
                    current = Some(Vec::new());
                }
                "VALARM" => skip_alarm = true,
                _ => {}
            }
            continue;
        }
        if property.name == "END" {
            match property.value.trim().to_ascii_uppercase().as_str() {
                "VEVENT" => {
                    if let Some(props) = current.take() {
                        events.push(build_raw_event(&props, owner_email)?);
                    }
                }
                "VALARM" => skip_alarm = false,
                _ => {}
            }
            continue;
        }
        if skip_alarm {
            continue;
        }
        if let Some(props) = current.as_mut() {
            props.push(property);
        }
    }
    if current.is_some() {
        return Err(CalendarError::Parse("unterminated VEVENT".to_owned()));
    }
    Ok(events)
}

fn build_raw_event(
    properties: &[Property],
    owner_email: Option<&str>,
) -> Result<RawEvent, CalendarError> {
    let mut uid = None;
    let mut summary = String::new();
    let mut location = None;
    let mut description = String::new();
    let mut url = None;
    let mut status = EventStatus::Accepted;
    let mut start = None;
    let mut end = None;
    let mut duration = None;
    let mut recurrence = None;
    let mut exdates = Vec::new();
    let mut rdates = Vec::new();
    let mut recurrence_id = None;
    let mut declined_by_owner = false;

    for property in properties {
        match property.name.as_str() {
            "UID" => uid = Some(truncate_chars(unescape_text(&property.value), 512)),
            "SUMMARY" => summary = truncate_chars(unescape_text(&property.value), MAX_TEXT_CHARS),
            "LOCATION" => {
                let text = truncate_chars(unescape_text(&property.value), MAX_TEXT_CHARS);
                if !text.trim().is_empty() {
                    location = Some(text);
                }
            }
            "DESCRIPTION" => {
                description = truncate_chars(unescape_text(&property.value), 8192);
            }
            "URL" => {
                let value = property.value.trim();
                if value.starts_with("http://") || value.starts_with("https://") {
                    url = Some(truncate_chars(value.to_owned(), 2048));
                }
            }
            "STATUS" => {
                let value = property.value.trim().to_ascii_uppercase();
                status = match value.as_str() {
                    "CANCELLED" => EventStatus::Cancelled,
                    "TENTATIVE" => EventStatus::Tentative,
                    _ => EventStatus::Accepted,
                };
            }
            "DTSTART" => {
                start = Some(parse_when(property)?);
            }
            "DTEND" => {
                end = Some(parse_when(property)?);
            }
            "DURATION" => {
                duration = Some(parse_duration(property.value.trim())?);
            }
            "RRULE" => {
                let rule = parse_rrule(property.value.trim())
                    .map_err(|error| CalendarError::Parse(error.to_string()))?;
                recurrence = Some(rule);
            }
            "EXDATE" => {
                for value in property.value.split(',') {
                    let mut derived = property.clone();
                    derived.value = value.trim().to_owned();
                    exdates.push(parse_when(&derived)?);
                }
            }
            "RDATE" => {
                for value in property.value.split(',') {
                    let mut derived = property.clone();
                    derived.value = value.trim().to_owned();
                    if let Ok(when) = parse_when(&derived) {
                        rdates.push(when);
                    }
                }
            }
            "RECURRENCE-ID" => {
                recurrence_id = Some(parse_when(property)?);
            }
            "ATTENDEE" => {
                if let Some(owner) = owner_email {
                    let email = property
                        .value
                        .trim()
                        .trim_start_matches("mailto:")
                        .trim_start_matches("MAILTO:")
                        .trim();
                    let partstat = property.param("PARTSTAT").unwrap_or("NEEDS-ACTION");
                    if email.eq_ignore_ascii_case(owner.trim())
                        && partstat.eq_ignore_ascii_case("DECLINED")
                    {
                        declined_by_owner = true;
                    }
                }
            }
            _ => {}
        }
    }
    let start = start.ok_or_else(|| CalendarError::Parse("VEVENT has no DTSTART".to_owned()))?;
    if declined_by_owner {
        status = EventStatus::Declined;
    }
    Ok(RawEvent {
        uid,
        summary,
        location,
        description,
        url,
        status,
        start,
        end,
        duration,
        recurrence,
        exdates,
        rdates,
        recurrence_id,
    })
}

fn parse_when(property: &Property) -> Result<When, CalendarError> {
    let value = property.value.trim();
    let is_date = property
        .param("VALUE")
        .is_some_and(|value| value.eq_ignore_ascii_case("DATE"))
        || value.len() == 8;
    if is_date {
        if value.len() != 8 {
            return Err(CalendarError::Parse("invalid DATE value".to_owned()));
        }
        let date = Date::new(
            parse_year_part(value, 0, 4)?,
            parse_date_part(value, 4, 6)?,
            parse_date_part(value, 6, 8)?,
        )
        .map_err(|_| CalendarError::Parse("invalid calendar date".to_owned()))?;
        return Ok(When::Date(date));
    }
    let utc = value.ends_with('Z');
    let core = if utc {
        &value[..value.len() - 1]
    } else {
        value
    };
    if core.len() != 15 || core.as_bytes()[8] != b'T' {
        return Err(CalendarError::Parse("invalid DATE-TIME value".to_owned()));
    }
    let date = Date::new(
        parse_year_part(core, 0, 4)?,
        parse_date_part(core, 4, 6)?,
        parse_date_part(core, 6, 8)?,
    )
    .map_err(|_| CalendarError::Parse("invalid calendar date".to_owned()))?;
    let time = Time::new(
        parse_date_part(core, 9, 11)?,
        parse_date_part(core, 11, 13)?,
        parse_date_part(core, 13, 15)?,
        0,
    )
    .map_err(|_| CalendarError::Parse("invalid calendar time".to_owned()))?;
    let zone = if utc {
        None
    } else {
        property.param("TZID").map(str::to_owned)
    };
    Ok(When::DateTime { date, time, zone })
}

fn parse_date_part(text: &str, start: usize, end: usize) -> Result<i8, CalendarError> {
    text.get(start..end)
        .ok_or_else(|| CalendarError::Parse("invalid date field".to_owned()))?
        .parse::<i8>()
        .map_err(|_| CalendarError::Parse("invalid date field".to_owned()))
}

fn parse_year_part(text: &str, start: usize, end: usize) -> Result<i16, CalendarError> {
    text.get(start..end)
        .ok_or_else(|| CalendarError::Parse("invalid date field".to_owned()))?
        .parse::<i16>()
        .map_err(|_| CalendarError::Parse("invalid date field".to_owned()))
}

fn parse_duration(text: &str) -> Result<ParsedDuration, CalendarError> {
    let rest = text
        .strip_prefix('P')
        .ok_or_else(|| CalendarError::Parse("invalid DURATION".to_owned()))?;
    if let Some(rest_negative) = rest.strip_prefix('-') {
        return Err(CalendarError::Parse(format!(
            "negative DURATION is not supported: {rest_negative}"
        )));
    }
    let mut days = 0i64;
    let mut seconds = 0i64;
    let mut in_time = false;
    let mut number = String::new();
    let mut saw_unit = false;
    for character in rest.chars() {
        if character.is_ascii_digit() {
            if number.len() >= 10 {
                return Err(CalendarError::Parse(
                    "DURATION value is too large".to_owned(),
                ));
            }
            number.push(character);
            continue;
        }
        if character == 'T' {
            if !number.is_empty() {
                return Err(CalendarError::Parse("invalid DURATION".to_owned()));
            }
            in_time = true;
            continue;
        }
        let amount = number
            .parse::<i64>()
            .map_err(|_| CalendarError::Parse("invalid DURATION".to_owned()))?;
        number.clear();
        match character.to_ascii_uppercase() {
            'W' if !in_time => days = days.saturating_add(amount.saturating_mul(7)),
            'D' if !in_time => days = days.saturating_add(amount),
            'H' if in_time => seconds = seconds.saturating_add(amount.saturating_mul(3600)),
            'M' if in_time => seconds = seconds.saturating_add(amount.saturating_mul(60)),
            'S' if in_time => seconds = seconds.saturating_add(amount),
            _ => return Err(CalendarError::Parse("invalid DURATION unit".to_owned())),
        }
        saw_unit = true;
        if days > 10_000 || seconds > 10_000 * 86_400 {
            return Err(CalendarError::Parse("DURATION is too large".to_owned()));
        }
    }
    if !number.is_empty() || !saw_unit {
        return Err(CalendarError::Parse("invalid DURATION".to_owned()));
    }
    Ok(ParsedDuration { seconds, days })
}

fn expand_raw(
    raw: &RawEvent,
    account_id: &str,
    calendar_id: &str,
    window: TimeRange,
    output: &mut Vec<Event>,
) -> Result<(), CalendarError> {
    let uid = event_uid(raw)?;
    let Some(rule) = &raw.recurrence else {
        return expand_single(raw, Some(&uid), account_id, calendar_id, window, output);
    };
    let anchor_date = raw.start.date();
    let start_time = match &raw.start {
        When::Date(_) => None,
        When::DateTime { time, .. } => Some(*time),
    };
    let zone = match &raw.start {
        When::DateTime { zone, .. } => zone.as_deref(),
        When::Date(_) => None,
    };
    let end_local = local_date_of(window.end, zone)?;
    let Some(max_date) = add_days(end_local, 2) else {
        return Ok(());
    };
    let mut until_date = None;
    if let Some(until) = &rule.until {
        until_date = match until {
            Until::Date(date) => Some(*date),
            Until::Local(date, _) => Some(*date),
            Until::Utc(timestamp) => {
                let local = timestamp_to_local(*timestamp, zone)?.date();
                Some(add_days(local, 1).unwrap_or(local))
            }
        };
    }
    let dates = expand_dates(rule, anchor_date, until_date, max_date)
        .map_err(|error| CalendarError::Parse(error.to_string()))?;
    let (duration_seconds, duration_days) = raw.duration()?;
    let exclusions = raw
        .exdates
        .iter()
        .map(|when| normalize_exclusion(when, zone, raw.all_day()))
        .collect::<Result<Vec<_>, _>>()?;
    let mut produced = 0usize;
    for date in dates {
        if produced >= MAX_OCCURRENCES {
            break;
        }
        if let Some(until) = &rule.until {
            match until {
                Until::Date(until_date) => {
                    if date > *until_date {
                        break;
                    }
                }
                Until::Local(until_date, until_time) => {
                    if date > *until_date
                        || (date == *until_date
                            && start_time.is_some_and(|time| time > *until_time))
                    {
                        break;
                    }
                }
                Until::Utc(until_timestamp) => {
                    let start = occurrence_start(date, start_time, zone, raw.all_day())?;
                    if start > *until_timestamp {
                        break;
                    }
                }
            }
        }
        if is_excluded(date, start_time, zone, raw.all_day(), &exclusions)? {
            continue;
        }
        let start = occurrence_start(date, start_time, zone, raw.all_day())?;
        let end = occurrence_end(start, date, duration_seconds, duration_days, raw.all_day())?;
        if window.overlaps(start, end) {
            output.push(build_event(raw, &uid, account_id, calendar_id, start, end));
            produced += 1;
        }
    }
    for rdate in &raw.rdates {
        let exclusions_for_extra = exclusions.clone();
        if is_excluded(
            rdate.date(),
            match rdate {
                When::Date(_) => None,
                When::DateTime { time, .. } => Some(*time),
            },
            match rdate {
                When::Date(_) => None,
                When::DateTime { zone, .. } => zone.as_deref(),
            },
            raw.all_day(),
            &exclusions_for_extra,
        )? {
            continue;
        }
        let start = rdate.to_timestamp()?;
        let all_day = raw.all_day();
        let end = if all_day {
            let days = duration_days.max(1);
            let end_date = add_days(rdate.date(), days).unwrap_or(rdate.date());
            utc_midnight(end_date)?
        } else {
            start
                .checked_add(duration_seconds.seconds())
                .map_err(|_| CalendarError::Parse("event end out of range".to_owned()))?
        };
        if window.overlaps(start, end) {
            output.push(build_event(raw, &uid, account_id, calendar_id, start, end));
        }
    }
    Ok(())
}

fn expand_single(
    raw: &RawEvent,
    uid: Option<&str>,
    account_id: &str,
    calendar_id: &str,
    window: TimeRange,
    output: &mut Vec<Event>,
) -> Result<(), CalendarError> {
    let uid = match uid {
        Some(uid) => uid.to_owned(),
        None => event_uid(raw)?,
    };
    let start = raw.start.to_timestamp()?;
    let (duration_seconds, duration_days) = raw.duration()?;
    let end = if raw.all_day() {
        let end_date = add_days(raw.start.date(), duration_days.max(1))
            .ok_or_else(|| CalendarError::Parse("event end out of range".to_owned()))?;
        utc_midnight(end_date)?
    } else if let Some(end) = &raw.end {
        end.to_timestamp()?
    } else {
        start
            .checked_add(duration_seconds.seconds())
            .map_err(|_| CalendarError::Parse("event end out of range".to_owned()))?
    };
    if window.overlaps(start, end) {
        output.push(build_event(raw, &uid, account_id, calendar_id, start, end));
    }
    Ok(())
}

fn build_event(
    raw: &RawEvent,
    uid: &str,
    account_id: &str,
    calendar_id: &str,
    start: Timestamp,
    end: Timestamp,
) -> Event {
    Event {
        uid: uid.to_owned(),
        account_id: account_id.to_owned(),
        calendar_id: calendar_id.to_owned(),
        title: if raw.summary.trim().is_empty() {
            "(No title)".to_owned()
        } else {
            raw.summary.clone()
        },
        start,
        end,
        all_day: raw.all_day(),
        location: raw.location.clone(),
        meeting_link: extract_meeting_link(
            raw.url.as_deref().unwrap_or_default(),
            raw.location.as_deref().unwrap_or_default(),
            &raw.description,
        ),
        status: raw.status,
    }
}

fn event_uid(raw: &RawEvent) -> Result<String, CalendarError> {
    if let Some(uid) = &raw.uid
        && !uid.trim().is_empty()
    {
        return Ok(uid.trim().to_owned());
    }
    let digest = Sha256::digest(format!(
        "{}|{}|{}",
        raw.summary,
        raw.start.to_timestamp()?.as_second(),
        raw.location.as_deref().unwrap_or_default()
    ));
    let mut text = String::with_capacity(digest.len() * 2);
    for byte in digest.iter().take(12) {
        text.push_str(&format!("{byte:02x}"));
    }
    Ok(format!("ics-{text}"))
}

#[derive(Clone, Debug)]
enum Exclusion {
    Date(Date),
    Instant(Timestamp),
}

fn normalize_exclusion(
    when: &When,
    start_zone: Option<&str>,
    all_day: bool,
) -> Result<Exclusion, CalendarError> {
    if all_day {
        return Ok(Exclusion::Date(when.date()));
    }
    match when {
        When::Date(date) => Ok(Exclusion::Date(*date)),
        When::DateTime { zone, .. } => {
            if zone.is_none() && start_zone.is_some() {
                let mut local = when.clone();
                if let When::DateTime {
                    date,
                    time,
                    zone: z,
                } = &mut local
                {
                    let _ = (date, time);
                    *z = start_zone.map(str::to_owned);
                }
                Ok(Exclusion::Instant(local.to_timestamp()?))
            } else {
                Ok(Exclusion::Instant(when.to_timestamp()?))
            }
        }
    }
}

fn is_excluded(
    date: Date,
    start_time: Option<Time>,
    zone: Option<&str>,
    all_day: bool,
    exclusions: &[Exclusion],
) -> Result<bool, CalendarError> {
    if exclusions.is_empty() {
        return Ok(false);
    }
    let start = occurrence_start(date, start_time, zone, all_day)?;
    for exclusion in exclusions {
        match exclusion {
            Exclusion::Date(excluded) => {
                if *excluded == date {
                    return Ok(true);
                }
            }
            Exclusion::Instant(instant) => {
                if *instant == start {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

fn occurrence_start(
    date: Date,
    time: Option<Time>,
    zone: Option<&str>,
    all_day: bool,
) -> Result<Timestamp, CalendarError> {
    if all_day {
        return utc_midnight(date);
    }
    let time = time.unwrap_or(Time::midnight());
    let datetime = date.at(
        time.hour(),
        time.minute(),
        time.second(),
        time.subsec_nanosecond(),
    );
    match zone {
        Some(name) => {
            let tz = TimeZone::get(name)
                .map_err(|_| CalendarError::Parse(format!("unknown time zone: {name}")))?;
            Ok(tz
                .to_zoned_datetime(datetime)
                .map_err(|_| CalendarError::Parse("invalid local time".to_owned()))?
                .timestamp())
        }
        None => Ok(TimeZone::UTC
            .to_zoned_datetime(datetime)
            .map_err(|_| CalendarError::Parse("invalid UTC time".to_owned()))?
            .timestamp()),
    }
}

fn occurrence_end(
    start: Timestamp,
    date: Date,
    duration_seconds: i64,
    duration_days: i64,
    all_day: bool,
) -> Result<Timestamp, CalendarError> {
    if all_day {
        let end_date = add_days(date, duration_days.max(1))
            .ok_or_else(|| CalendarError::Parse("event end out of range".to_owned()))?;
        utc_midnight(end_date)
    } else {
        start
            .checked_add(duration_seconds.seconds())
            .map_err(|_| CalendarError::Parse("event end out of range".to_owned()))
    }
}

fn utc_midnight(date: Date) -> Result<Timestamp, CalendarError> {
    TimeZone::UTC
        .to_zoned_datetime(date.at(0, 0, 0, 0))
        .map(|zoned| zoned.timestamp())
        .map_err(|_| CalendarError::Parse("date out of range".to_owned()))
}

fn add_days(date: Date, days: i64) -> Option<Date> {
    date.checked_add(days.days()).ok()
}

fn days_between(start: Date, end: Date) -> i64 {
    end.since(start)
        .map(|span| i64::from(span.get_days()))
        .unwrap_or(1)
        .max(1)
}

fn local_date_of(timestamp: Timestamp, zone: Option<&str>) -> Result<Date, CalendarError> {
    Ok(timestamp_to_local(timestamp, zone)?.date())
}

fn timestamp_to_local(
    timestamp: Timestamp,
    zone: Option<&str>,
) -> Result<jiff::ZonedDateTime, CalendarError> {
    match zone {
        Some(name) => {
            let tz = TimeZone::get(name)
                .map_err(|_| CalendarError::Parse(format!("unknown time zone: {name}")))?;
            Ok(timestamp.to_zoned_datetime(tz))
        }
        None => Ok(timestamp.to_zoned_datetime(TimeZone::UTC)),
    }
}

fn unescape_text(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(character) = chars.next() {
        if character != '\\' {
            output.push(character);
            continue;
        }
        match chars.next() {
            Some('n') | Some('N') => output.push('\n'),
            Some(',') => output.push(','),
            Some(';') => output.push(';'),
            Some('\\') => output.push('\\'),
            Some(other) => {
                output.push('\\');
                output.push(other);
            }
            None => output.push('\\'),
        }
    }
    output
}

fn truncate_chars(text: String, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text;
    }
    text.chars().take(limit).collect()
}

pub(crate) fn extract_meeting_link(url: &str, location: &str, description: &str) -> Option<String> {
    const HOSTS: [&str; 7] = [
        "teams.microsoft.com",
        "teams.live.com",
        "meet.google.com",
        "zoom.us",
        "webex.com",
        "whereby.com",
        "meet.jit.si",
    ];
    let mut first_url = None;
    for text in [url, location, description] {
        let mut rest = text;
        while let Some(index) = rest.find("http://").or_else(|| rest.find("https://")) {
            let tail = &rest[index..];
            let end = tail
                .find(|character: char| {
                    character.is_whitespace()
                        || matches!(character, '<' | '>' | '"' | '\'' | ')' | ']' | '}')
                })
                .unwrap_or(tail.len());
            let candidate = tail[..end].trim_end_matches(['.', ',', ';']);
            if candidate.len() >= 8 {
                let lower = candidate.to_ascii_lowercase();
                if HOSTS.iter().any(|host| lower.contains(host)) {
                    return Some(candidate.to_owned());
                }
                if first_url.is_none() {
                    first_url = Some(candidate.to_owned());
                }
            }
            rest = &tail[end..];
            if rest.is_empty() {
                break;
            }
            rest = &rest[1..];
        }
    }
    if url.starts_with("http://") || url.starts_with("https://") {
        return Some(url.to_owned());
    }
    first_url
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn range(start: &str, end: &str) -> TimeRange {
        TimeRange::new(at(start), at(end)).unwrap()
    }

    fn sample_ics() -> &'static str {
        "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
BEGIN:VEVENT\r\n\
UID:meeting-1\r\n\
SUMMARY:Planning\\, review\r\n\
LOCATION:Room 1\r\n\
DESCRIPTION:Join https://meet.example.test/abc now\r\n\
DTSTART:20261216T100000Z\r\n\
DTEND:20261216T110000Z\r\n\
ATTENDEE;PARTSTAT=ACCEPTED:mailto:user@example.test\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n"
    }

    #[test]
    fn parses_basic_event_and_unfolds() {
        let ics = sample_ics().replace("SUMMARY:Planning", "SUMMARY:Plan\r\n ning");
        let events = parse_ics(
            &ics,
            "personal",
            "ics",
            Some("user@example.test"),
            range("2026-12-16T00:00:00Z", "2026-12-17T00:00:00Z"),
        )
        .unwrap();
        assert_eq!(events.len(), 1);
        let event = &events[0];
        assert_eq!(event.uid, "meeting-1");
        assert_eq!(event.title, "Planning, review");
        assert_eq!(event.location.as_deref(), Some("Room 1"));
        assert_eq!(event.start, at("2026-12-16T10:00:00Z"));
        assert_eq!(event.end, at("2026-12-16T11:00:00Z"));
        assert!(
            event
                .meeting_link
                .as_deref()
                .unwrap()
                .contains("meet.example.test")
        );
    }

    #[test]
    fn hides_declined_owner_and_marks_cancelled() {
        let ics = sample_ics().replace("PARTSTAT=ACCEPTED", "PARTSTAT=DECLINED");
        let events = parse_ics(
            &ics,
            "a",
            "c",
            Some("USER@example.test"),
            range("2026-12-16T00:00:00Z", "2026-12-17T00:00:00Z"),
        )
        .unwrap();
        assert_eq!(events[0].status, EventStatus::Declined);
        let cancelled = ics
            .replace("PARTSTAT=DECLINED", "PARTSTAT=ACCEPTED")
            .replace("STATUS", "X-STATUS");
        let events = parse_ics(
            &cancelled.replace("UID:meeting-1", "UID:meeting-1\r\nSTATUS:CANCELLED"),
            "a",
            "c",
            None,
            range("2026-12-16T00:00:00Z", "2026-12-17T00:00:00Z"),
        )
        .unwrap();
        assert_eq!(events[0].status, EventStatus::Cancelled);
    }

    #[test]
    fn all_day_events_are_exclusive_end() {
        let ics = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:day\nSUMMARY:Holiday\nDTSTART;VALUE=DATE:20261220\nDTEND;VALUE=DATE:20261222\nEND:VEVENT\nEND:VCALENDAR\n";
        let events = parse_ics(
            ics,
            "a",
            "c",
            None,
            range("2026-12-19T00:00:00Z", "2026-12-25T00:00:00Z"),
        )
        .unwrap();
        assert_eq!(events.len(), 1);
        assert!(events[0].all_day);
        assert_eq!(events[0].start, at("2026-12-20T00:00:00Z"));
        assert_eq!(events[0].end, at("2026-12-22T00:00:00Z"));
    }

    #[test]
    fn expands_monthly_and_yearly_timed_events_in_zone() {
        let ics = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:monthly\nSUMMARY:Payday\nDTSTART;TZID=Asia/Kathmandu:20260131T090000\nDURATION:PT30M\nRRULE:FREQ=MONTHLY;COUNT=3\nEND:VEVENT\nBEGIN:VEVENT\nUID:yearly\nSUMMARY:Birthday\nDTSTART;VALUE=DATE:20240229\nRRULE:FREQ=YEARLY;COUNT=2\nEND:VEVENT\nEND:VCALENDAR\n";
        let events = parse_ics(
            ics,
            "a",
            "c",
            None,
            range("2026-01-01T00:00:00Z", "2030-12-31T00:00:00Z"),
        )
        .unwrap();
        let monthly: Vec<_> = events
            .iter()
            .filter(|event| event.uid == "monthly")
            .collect();
        assert_eq!(monthly.len(), 3);
        // 09:00 Nepal time is 03:15 UTC.
        assert_eq!(monthly[0].start, at("2026-01-31T03:15:00Z"));
        assert_eq!(monthly[1].start, at("2026-03-31T03:15:00Z"));
        assert_eq!(monthly[1].end, at("2026-03-31T03:45:00Z"));
        let yearly: Vec<_> = events
            .iter()
            .filter(|event| event.uid == "yearly")
            .collect();
        assert_eq!(yearly.len(), 1);
        assert_eq!(yearly[0].start, at("2028-02-29T00:00:00Z"));
    }

    #[test]
    fn applies_exdate_and_recurrence_override() {
        let ics = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:weekly\nSUMMARY:Standup\nDTSTART:20261201T090000Z\nDURATION:PT15M\nRRULE:FREQ=WEEKLY;COUNT=3\nEXDATE:20261208T090000Z\nEND:VEVENT\nBEGIN:VEVENT\nUID:weekly\nRECURRENCE-ID:20261215T090000Z\nSUMMARY:Moved standup\nDTSTART:20261215T100000Z\nDURATION:PT15M\nEND:VEVENT\nEND:VCALENDAR\n";
        let events = parse_ics(
            ics,
            "a",
            "c",
            None,
            range("2026-12-01T00:00:00Z", "2027-01-01T00:00:00Z"),
        )
        .unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].title, "Standup");
        assert_eq!(events[0].start, at("2026-12-01T09:00:00Z"));
        assert_eq!(events[1].title, "Moved standup");
        assert_eq!(events[1].start, at("2026-12-15T10:00:00Z"));
    }

    #[test]
    fn refuses_oversized_and_bad_events() {
        let huge = " ".repeat(MAX_ICS_BYTES + 1);
        assert!(matches!(
            parse_ics(
                &huge,
                "a",
                "c",
                None,
                range("2026-01-01T00:00:00Z", "2026-01-02T00:00:00Z")
            ),
            Err(CalendarError::TooLarge)
        ));
        let bad = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:x\nDTSTART:20260230T090000Z\nEND:VEVENT\nEND:VCALENDAR\n";
        assert!(matches!(
            parse_ics(
                bad,
                "a",
                "c",
                None,
                range("2026-01-01T00:00:00Z", "2026-01-02T00:00:00Z")
            ),
            Err(CalendarError::Parse(_))
        ));
    }
}
