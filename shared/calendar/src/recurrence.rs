//! RFC 5545 recurrence rules, including monthly and yearly expansion.

use jiff::Timestamp;
use jiff::ToSpan;
use jiff::civil::{Date, Time, Weekday};
use thiserror::Error;

/// Largest number of occurrences returned for a single event.
pub const MAX_OCCURRENCES: usize = 20_000;

/// Highest iteration periods searched before giving up.
const MAX_PERIODS: u32 = 200_000;

/// How often an event repeats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Freq {
    /// Every N days.
    Daily,
    /// Every N weeks.
    Weekly,
    /// Every N months.
    Monthly,
    /// Every N years.
    Yearly,
}

/// Parsed RRULE.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecurrenceRule {
    /// Repetition frequency.
    pub freq: Freq,
    /// Period interval, at least 1.
    pub interval: u32,
    /// Maximum occurrences including DTSTART.
    pub count: Option<u32>,
    /// Last allowed occurrence.
    pub until: Option<Until>,
    /// Weekday selectors with optional nth-week position.
    pub by_weekday: Vec<ByDay>,
    /// Month-day selectors, positive from the start or negative from the end.
    pub by_month_day: Vec<i8>,
    /// Month selectors.
    pub by_month: Vec<i8>,
    /// Position selectors applied after sorting one period's candidates.
    pub by_set_pos: Vec<i16>,
    /// First weekday of a week for weekly rules.
    pub week_start: Weekday,
}

/// End condition of a recurrence rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Until {
    /// Date-only end, inclusive.
    Date(Date),
    /// Local datetime end, resolved against the event's zone.
    Local(Date, Time),
    /// UTC instant end, inclusive.
    Utc(Timestamp),
}

/// Weekday selector such as `MO`, `2TU` or `-1FR`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ByDay {
    /// Weekday name.
    pub weekday: Weekday,
    /// 1-based occurrence within a month or year; negative counts from the end.
    pub ordinal: Option<i8>,
}

/// Why an RRULE could not be parsed.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum RecurrenceError {
    /// The rule text exceeded the allowed length.
    #[error("recurrence rule is too long")]
    TooLong,
    /// FREQ was missing or unknown.
    #[error("invalid recurrence frequency")]
    InvalidFrequency,
    /// A number was outside its allowed range.
    #[error("invalid recurrence value: {0}")]
    InvalidValue(&'static str),
    /// A weekday selector was malformed.
    #[error("invalid weekday selector")]
    InvalidWeekday,
    /// The UNTIL value was not a valid iCalendar date or time.
    #[error("invalid UNTIL value")]
    InvalidUntil,
    /// A required key was missing.
    #[error("recurrence rule needs FREQ")]
    MissingFrequency,
}

/// Parses an RRULE property value without the `RRULE:` prefix.
pub fn parse_rrule(text: &str) -> Result<RecurrenceRule, RecurrenceError> {
    if text.len() > 1024 {
        return Err(RecurrenceError::TooLong);
    }
    let mut freq = None;
    let mut interval = 1u32;
    let mut count = None;
    let mut until = None;
    let mut by_weekday = Vec::new();
    let mut by_month_day = Vec::new();
    let mut by_month = Vec::new();
    let mut by_set_pos = Vec::new();
    let mut week_start = Weekday::Monday;

    for part in text.split(';') {
        if part.trim().is_empty() {
            continue;
        }
        let (key, value) = part
            .split_once('=')
            .ok_or(RecurrenceError::InvalidValue("missing ="))?;
        let key = key.trim().to_ascii_uppercase();
        let value = value.trim();
        match key.as_str() {
            "FREQ" => {
                freq = Some(match value.to_ascii_uppercase().as_str() {
                    "DAILY" => Freq::Daily,
                    "WEEKLY" => Freq::Weekly,
                    "MONTHLY" => Freq::Monthly,
                    "YEARLY" => Freq::Yearly,
                    _ => return Err(RecurrenceError::InvalidFrequency),
                });
            }
            "INTERVAL" => {
                let parsed = value
                    .parse::<u32>()
                    .map_err(|_| RecurrenceError::InvalidValue("INTERVAL"))?;
                if !(1..=1000).contains(&parsed) {
                    return Err(RecurrenceError::InvalidValue("INTERVAL"));
                }
                interval = parsed;
            }
            "COUNT" => {
                let parsed = value
                    .parse::<u32>()
                    .map_err(|_| RecurrenceError::InvalidValue("COUNT"))?;
                if parsed == 0 || parsed > 100_000 {
                    return Err(RecurrenceError::InvalidValue("COUNT"));
                }
                count = Some(parsed);
            }
            "UNTIL" => {
                until = Some(parse_until(value)?);
            }
            "BYDAY" => {
                by_weekday.clear();
                for item in value.split(',') {
                    if by_weekday.len() >= 32 {
                        return Err(RecurrenceError::InvalidValue("BYDAY"));
                    }
                    by_weekday.push(parse_by_day(item)?);
                }
                if by_weekday.is_empty() {
                    return Err(RecurrenceError::InvalidWeekday);
                }
            }
            "BYMONTHDAY" => {
                by_month_day.clear();
                for item in value.split(',') {
                    if by_month_day.len() >= 64 {
                        return Err(RecurrenceError::InvalidValue("BYMONTHDAY"));
                    }
                    let parsed = item
                        .parse::<i8>()
                        .map_err(|_| RecurrenceError::InvalidValue("BYMONTHDAY"))?;
                    if parsed == 0 || !(-31..=31).contains(&parsed) {
                        return Err(RecurrenceError::InvalidValue("BYMONTHDAY"));
                    }
                    by_month_day.push(parsed);
                }
                if by_month_day.is_empty() {
                    return Err(RecurrenceError::InvalidValue("BYMONTHDAY"));
                }
            }
            "BYMONTH" => {
                by_month.clear();
                for item in value.split(',') {
                    if by_month.len() >= 12 {
                        return Err(RecurrenceError::InvalidValue("BYMONTH"));
                    }
                    let parsed = item
                        .parse::<i8>()
                        .map_err(|_| RecurrenceError::InvalidValue("BYMONTH"))?;
                    if !(1..=12).contains(&parsed) {
                        return Err(RecurrenceError::InvalidValue("BYMONTH"));
                    }
                    by_month.push(parsed);
                }
                if by_month.is_empty() {
                    return Err(RecurrenceError::InvalidValue("BYMONTH"));
                }
            }
            "BYSETPOS" => {
                by_set_pos.clear();
                for item in value.split(',') {
                    if by_set_pos.len() >= 64 {
                        return Err(RecurrenceError::InvalidValue("BYSETPOS"));
                    }
                    let parsed = item
                        .parse::<i16>()
                        .map_err(|_| RecurrenceError::InvalidValue("BYSETPOS"))?;
                    if parsed == 0 {
                        return Err(RecurrenceError::InvalidValue("BYSETPOS"));
                    }
                    by_set_pos.push(parsed);
                }
                if by_set_pos.is_empty() {
                    return Err(RecurrenceError::InvalidValue("BYSETPOS"));
                }
            }
            "WKST" => {
                week_start = parse_weekday(value)?;
            }
            // Unknown extension parameters are ignored so new server rules still load.
            _ => {}
        }
    }
    let freq = freq.ok_or(RecurrenceError::MissingFrequency)?;
    Ok(RecurrenceRule {
        freq,
        interval,
        count,
        until,
        by_weekday,
        by_month_day,
        by_month,
        by_set_pos,
        week_start,
    })
}

fn parse_until(value: &str) -> Result<Until, RecurrenceError> {
    let bytes = value.as_bytes();
    if bytes.len() == 8 && bytes.iter().all(u8::is_ascii_digit) {
        let date = Date::new(
            parse_i16(&value[0..4])?,
            parse_i8(&value[4..6])?,
            parse_i8(&value[6..8])?,
        )
        .map_err(|_| RecurrenceError::InvalidUntil)?;
        return Ok(Until::Date(date));
    }
    let utc = value.ends_with('Z');
    let core = if utc {
        &value[..value.len() - 1]
    } else {
        value
    };
    if core.len() != 15 || core.as_bytes()[8] != b'T' {
        return Err(RecurrenceError::InvalidUntil);
    }
    let date = Date::new(
        parse_i16(&core[0..4])?,
        parse_i8(&core[4..6])?,
        parse_i8(&core[6..8])?,
    )
    .map_err(|_| RecurrenceError::InvalidUntil)?;
    let time = Time::new(
        parse_i8(&core[9..11])?,
        parse_i8(&core[11..13])?,
        parse_i8(&core[13..15])?,
        0,
    )
    .map_err(|_| RecurrenceError::InvalidUntil)?;
    if utc {
        let text = format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            date.year(),
            date.month(),
            date.day(),
            time.hour(),
            time.minute(),
            time.second()
        );
        let timestamp = text
            .parse::<Timestamp>()
            .map_err(|_| RecurrenceError::InvalidUntil)?;
        Ok(Until::Utc(timestamp))
    } else {
        Ok(Until::Local(date, time))
    }
}

fn parse_i16(text: &str) -> Result<i16, RecurrenceError> {
    text.parse::<i16>()
        .map_err(|_| RecurrenceError::InvalidUntil)
}

fn parse_i8(text: &str) -> Result<i8, RecurrenceError> {
    text.parse::<i8>()
        .map_err(|_| RecurrenceError::InvalidUntil)
}

fn parse_by_day(text: &str) -> Result<ByDay, RecurrenceError> {
    let text = text.trim().to_ascii_uppercase();
    if text.len() < 2 {
        return Err(RecurrenceError::InvalidWeekday);
    }
    let (prefix, suffix) = text.split_at(text.len() - 2);
    let weekday = parse_weekday(suffix)?;
    if prefix.is_empty() {
        return Ok(ByDay {
            weekday,
            ordinal: None,
        });
    }
    let ordinal = prefix
        .parse::<i8>()
        .map_err(|_| RecurrenceError::InvalidWeekday)?;
    if ordinal == 0 || !(-53..=53).contains(&ordinal) {
        return Err(RecurrenceError::InvalidWeekday);
    }
    Ok(ByDay {
        weekday,
        ordinal: Some(ordinal),
    })
}

fn parse_weekday(text: &str) -> Result<Weekday, RecurrenceError> {
    match text.trim().to_ascii_uppercase().as_str() {
        "MO" => Ok(Weekday::Monday),
        "TU" => Ok(Weekday::Tuesday),
        "WE" => Ok(Weekday::Wednesday),
        "TH" => Ok(Weekday::Thursday),
        "FR" => Ok(Weekday::Friday),
        "SA" => Ok(Weekday::Saturday),
        "SU" => Ok(Weekday::Sunday),
        _ => Err(RecurrenceError::InvalidWeekday),
    }
}

/// Expands a rule into sorted civil dates within `[anchor, max_date]`.
///
/// `until_date` lets a caller resolve UTC or local `UNTIL` values to a local date
/// before expansion; the rule's own date-only UNTIL is also applied.
pub fn expand_dates(
    rule: &RecurrenceRule,
    anchor: Date,
    until_date: Option<Date>,
    max_date: Date,
) -> Result<Vec<Date>, RecurrenceError> {
    if max_date < anchor {
        return Ok(Vec::new());
    }
    let mut limit = max_date;
    if let Some(Until::Date(date)) = rule.until
        && date < limit
    {
        limit = date;
    }
    if let Some(date) = until_date
        && date < limit
    {
        limit = date;
    }
    let cap = rule
        .count
        .map(|count| usize::try_from(count).unwrap_or(MAX_OCCURRENCES))
        .unwrap_or(MAX_OCCURRENCES)
        .min(MAX_OCCURRENCES);
    let mut dates = Vec::new();
    if cap == 0 {
        return Ok(dates);
    }
    let mut seen = 0usize;
    let mut period = 0u32;
    while period < MAX_PERIODS && dates.len() < cap {
        if rule.freq == Freq::Daily {
            let days = i64::from(period).checked_mul(i64::from(rule.interval));
            let base = days.and_then(|days| anchor.checked_add(days.days()).ok());
            match base {
                Some(date) if date > limit => return Ok(dates),
                None => return Ok(dates),
                Some(_) => {}
            }
        }
        let mut candidates: Vec<Date> = match rule.freq {
            Freq::Daily => daily_candidate(rule, anchor, period).into_iter().collect(),
            Freq::Weekly => weekly_candidates(rule, anchor, period),
            Freq::Monthly => monthly_candidates(rule, anchor, period),
            Freq::Yearly => yearly_candidates(rule, anchor, period),
        };
        candidates.sort_unstable_by_key(|date| (date.year(), date.month(), date.day()));
        candidates.dedup();
        if rule.freq != Freq::Daily {
            apply_set_pos(rule, &mut candidates);
        }
        for date in candidates {
            if date < anchor {
                continue;
            }
            if date > limit {
                return Ok(dates);
            }
            if let Some(Until::Local(until_day, _)) = rule.until
                && date > until_day
            {
                return Ok(dates);
            }
            if seen >= cap {
                return Ok(dates);
            }
            seen += 1;
            dates.push(date);
            if dates.len() >= cap {
                return Ok(dates);
            }
        }
        period += 1;
    }
    Ok(dates)
}

fn apply_set_pos(rule: &RecurrenceRule, candidates: &mut Vec<Date>) {
    if rule.by_set_pos.is_empty() {
        return;
    }
    let length = i16::try_from(candidates.len()).unwrap_or(i16::MAX);
    let mut picked = Vec::new();
    for position in &rule.by_set_pos {
        let index = if *position > 0 {
            position - 1
        } else {
            length + position
        };
        if index >= 0 && index < length {
            picked.push(candidates[usize::try_from(index).unwrap_or(0)]);
        }
    }
    picked.sort_unstable_by_key(|date| (date.year(), date.month(), date.day()));
    picked.dedup();
    *candidates = picked;
}

fn daily_candidate(rule: &RecurrenceRule, anchor: Date, period: u32) -> Option<Date> {
    let days = i64::from(period).checked_mul(i64::from(rule.interval))?;
    let date = anchor.checked_add(days.days()).ok()?;
    if matches_filters(rule, date) {
        Some(date)
    } else {
        None
    }
}

fn weekly_candidates(rule: &RecurrenceRule, anchor: Date, period: u32) -> Vec<Date> {
    let weekdays = if rule.by_weekday.is_empty() {
        vec![ByDay {
            weekday: anchor.weekday(),
            ordinal: None,
        }]
    } else {
        rule.by_weekday.clone()
    };
    let start_offset = weekday_offset(anchor.weekday(), rule.week_start);
    let Some(week_start) = anchor.checked_add((-i64::from(start_offset)).days()).ok() else {
        return Vec::new();
    };
    let shift = i64::from(period)
        .saturating_mul(i64::from(rule.interval))
        .saturating_mul(7);
    let Some(base) = week_start.checked_add(shift.days()).ok() else {
        return Vec::new();
    };
    let mut dates = Vec::new();
    for selector in weekdays {
        let offset = weekday_offset(selector.weekday, rule.week_start);
        if let Ok(date) = base.checked_add(i64::from(offset).days())
            && matches_filters(rule, date)
        {
            dates.push(date);
        }
    }
    dates
}

fn weekday_offset(weekday: Weekday, week_start: Weekday) -> u8 {
    let weekday = i16::from(weekday.to_monday_zero_offset());
    let start = i16::from(week_start.to_monday_zero_offset());
    u8::try_from((weekday - start).rem_euclid(7)).unwrap_or(0)
}

fn monthly_candidates(rule: &RecurrenceRule, anchor: Date, period: u32) -> Vec<Date> {
    let Some((year, month)) = shift_month(anchor, period, rule.interval) else {
        return Vec::new();
    };
    if !rule.by_month.is_empty() && !rule.by_month.contains(&month) {
        return Vec::new();
    }
    let Some(dim) = days_in_month(year, month) else {
        return Vec::new();
    };
    let mut dates = Vec::new();
    if !rule.by_month_day.is_empty() {
        for day in &rule.by_month_day {
            if let Some(actual) = resolve_month_day(*day, dim)
                && let Ok(date) = Date::new(year, month, actual)
                && (rule.by_weekday.is_empty()
                    || rule
                        .by_weekday
                        .iter()
                        .any(|selector| selector.weekday == date.weekday()))
            {
                dates.push(date);
            }
        }
    } else if !rule.by_weekday.is_empty() {
        for selector in &rule.by_weekday {
            dates.extend(select_weekdays_in_month(year, month, *selector));
        }
    } else if anchor.day() <= dim
        && let Ok(date) = Date::new(year, month, anchor.day())
    {
        dates.push(date);
    }
    dates
}

fn yearly_candidates(rule: &RecurrenceRule, anchor: Date, period: u32) -> Vec<Date> {
    let year = i64::from(anchor.year())
        .saturating_add(i64::from(period).saturating_mul(i64::from(rule.interval)));
    let Ok(year) = i16::try_from(year) else {
        return Vec::new();
    };
    let mut dates = Vec::new();
    if rule.by_weekday.is_empty() && rule.by_month_day.is_empty() {
        let months: Vec<i8> = if rule.by_month.is_empty() {
            vec![anchor.month()]
        } else {
            rule.by_month.clone()
        };
        for month in months {
            if let Ok(date) = Date::new(year, month, anchor.day()) {
                dates.push(date);
            }
        }
        return dates;
    }
    let months: Vec<i8> = if rule.by_month.is_empty() {
        (1..=12).collect()
    } else {
        rule.by_month.clone()
    };
    if !rule.by_month_day.is_empty() {
        for month in &months {
            let Some(dim) = days_in_month(year, *month) else {
                continue;
            };
            for day in &rule.by_month_day {
                if let Some(actual) = resolve_month_day(*day, dim)
                    && let Ok(date) = Date::new(year, *month, actual)
                    && (rule.by_weekday.is_empty()
                        || rule
                            .by_weekday
                            .iter()
                            .any(|selector| selector.weekday == date.weekday()))
                {
                    dates.push(date);
                }
            }
        }
        return dates;
    }
    if !rule.by_month.is_empty() {
        for month in &months {
            for selector in &rule.by_weekday {
                dates.extend(select_weekdays_in_month(year, *month, *selector));
            }
        }
    } else {
        for selector in &rule.by_weekday {
            dates.extend(select_weekdays_in_year(year, *selector));
        }
    }
    dates
}

fn matches_filters(rule: &RecurrenceRule, date: Date) -> bool {
    if !rule.by_month.is_empty() && !rule.by_month.contains(&date.month()) {
        return false;
    }
    if !rule.by_month_day.is_empty() {
        let dim = days_in_month(date.year(), date.month()).unwrap_or(0);
        let matched = rule
            .by_month_day
            .iter()
            .any(|day| resolve_month_day(*day, dim).is_some_and(|actual| actual == date.day()));
        if !matched {
            return false;
        }
    }
    rule.by_weekday.is_empty()
        || rule
            .by_weekday
            .iter()
            .any(|selector| selector.weekday == date.weekday())
}

fn shift_month(anchor: Date, period: u32, interval: u32) -> Option<(i16, i8)> {
    let start = i64::from(anchor.year()) * 12 + i64::from(anchor.month() - 1);
    let add = i64::from(period).checked_mul(i64::from(interval))?;
    let total = start.checked_add(add)?;
    let year = i16::try_from(total.div_euclid(12)).ok()?;
    let month = i8::try_from(total.rem_euclid(12) + 1).ok()?;
    Some((year, month))
}

fn days_in_month(year: i16, month: i8) -> Option<i8> {
    Date::new(year, month, 1)
        .ok()
        .map(|date| date.days_in_month())
}

fn resolve_month_day(day: i8, dim: i8) -> Option<i8> {
    let actual = if day > 0 { day } else { dim + day + 1 };
    (actual >= 1 && actual <= dim).then_some(actual)
}

fn select_weekdays_in_month(year: i16, month: i8, selector: ByDay) -> Vec<Date> {
    let Some(dim) = days_in_month(year, month) else {
        return Vec::new();
    };
    let mut matches = Vec::new();
    for day in 1..=dim {
        if let Ok(date) = Date::new(year, month, day)
            && date.weekday() == selector.weekday
        {
            matches.push(date);
        }
    }
    pick_ordinals(&matches, selector.ordinal)
}

fn select_weekdays_in_year(year: i16, selector: ByDay) -> Vec<Date> {
    let mut matches = Vec::new();
    for month in 1..=12 {
        let Some(dim) = days_in_month(year, month) else {
            continue;
        };
        for day in 1..=dim {
            if let Ok(date) = Date::new(year, month, day)
                && date.weekday() == selector.weekday
            {
                matches.push(date);
            }
        }
    }
    pick_ordinals(&matches, selector.ordinal)
}

fn pick_ordinals(dates: &[Date], ordinal: Option<i8>) -> Vec<Date> {
    match ordinal {
        None => dates.to_vec(),
        Some(value) if value > 0 => dates
            .get(usize::from(value as u8 - 1))
            .copied()
            .into_iter()
            .collect(),
        Some(value) => dates
            .len()
            .checked_sub(value.unsigned_abs() as usize)
            .and_then(|index| dates.get(index).copied())
            .into_iter()
            .collect(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn date(year: i16, month: i8, day: i8) -> Date {
        Date::new(year, month, day).unwrap()
    }

    fn expand(rule: &str, anchor: Date, max: Date) -> Vec<Date> {
        let parsed = parse_rrule(rule).unwrap();
        expand_dates(&parsed, anchor, None, max).unwrap()
    }

    #[test]
    fn parses_and_expands_daily_and_weekly_rules() {
        let dates = expand(
            "FREQ=DAILY;INTERVAL=2;COUNT=3",
            date(2026, 1, 1),
            date(2026, 2, 1),
        );
        assert_eq!(
            dates,
            vec![date(2026, 1, 1), date(2026, 1, 3), date(2026, 1, 5)]
        );
        let weekly = expand(
            "FREQ=WEEKLY;BYDAY=MO,WE;COUNT=4",
            date(2026, 1, 1),
            date(2026, 2, 1),
        );
        // 2026-01-01 is Thursday; the first week yields Monday 5 January.
        assert_eq!(
            weekly,
            vec![
                date(2026, 1, 5),
                date(2026, 1, 7),
                date(2026, 1, 12),
                date(2026, 1, 14)
            ]
        );
    }

    #[test]
    fn monthly_rules_skip_missing_days() {
        let dates = expand(
            "FREQ=MONTHLY;COUNT=4",
            date(2026, 1, 31),
            date(2026, 12, 31),
        );
        assert_eq!(
            dates,
            vec![
                date(2026, 1, 31),
                date(2026, 3, 31),
                date(2026, 5, 31),
                date(2026, 7, 31)
            ]
        );
    }

    #[test]
    fn monthly_by_day_and_negative_month_day() {
        let second_monday = expand(
            "FREQ=MONTHLY;BYDAY=2MO;COUNT=3",
            date(2026, 1, 1),
            date(2026, 6, 1),
        );
        assert_eq!(
            second_monday,
            vec![date(2026, 1, 12), date(2026, 2, 9), date(2026, 3, 9)]
        );
        let last_day = expand(
            "FREQ=MONTHLY;BYMONTHDAY=-1;COUNT=3",
            date(2026, 1, 31),
            date(2026, 12, 31),
        );
        assert_eq!(
            last_day,
            vec![date(2026, 1, 31), date(2026, 2, 28), date(2026, 3, 31)]
        );
    }

    #[test]
    fn yearly_rules_handle_bymonth_and_leap_day() {
        let thanksgiving = expand(
            "FREQ=YEARLY;BYMONTH=11;BYDAY=4TH;COUNT=2",
            date(2026, 11, 1),
            date(2030, 12, 31),
        );
        assert_eq!(thanksgiving, vec![date(2026, 11, 26), date(2027, 11, 25)]);
        let leap = expand("FREQ=YEARLY;COUNT=3", date(2024, 2, 29), date(2035, 12, 31));
        assert_eq!(
            leap,
            vec![date(2024, 2, 29), date(2028, 2, 29), date(2032, 2, 29)]
        );
    }

    #[test]
    fn until_date_stops_expansion() {
        let dates = expand(
            "FREQ=MONTHLY;UNTIL=20260331",
            date(2026, 1, 15),
            date(2027, 1, 1),
        );
        assert_eq!(
            dates,
            vec![date(2026, 1, 15), date(2026, 2, 15), date(2026, 3, 15)]
        );
    }

    #[test]
    fn yearly_by_set_pos_and_bysetpos() {
        let last_weekday = expand(
            "FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1;COUNT=2",
            date(2026, 1, 1),
            date(2026, 12, 31),
        );
        assert_eq!(last_weekday, vec![date(2026, 1, 30), date(2026, 2, 27)]);
    }

    #[test]
    fn malformed_rules_report_errors() {
        assert_eq!(
            parse_rrule("").unwrap_err(),
            RecurrenceError::MissingFrequency
        );
        assert_eq!(
            parse_rrule("FREQ=HOURLY").unwrap_err(),
            RecurrenceError::InvalidFrequency
        );
        assert_eq!(
            parse_rrule("FREQ=DAILY;INTERVAL=0").unwrap_err(),
            RecurrenceError::InvalidValue("INTERVAL")
        );
        assert_eq!(
            parse_rrule("FREQ=WEEKLY;BYDAY=XX").unwrap_err(),
            RecurrenceError::InvalidWeekday
        );
        assert_eq!(
            parse_rrule("FREQ=DAILY;UNTIL=20260230").unwrap_err(),
            RecurrenceError::InvalidUntil
        );
    }

    #[test]
    fn parses_all_rule_parts_and_ignores_unknown_keys() {
        let rule = parse_rrule(
            "freq=yearly;interval=2;count=5;until=20261231T235959Z;byday=-1FR,2MO;bymonthday=1,-1;bymonth=3,6;bysetpos=1,-1;wkst=SU;x-custom=1",
        )
        .unwrap();
        assert_eq!(rule.freq, Freq::Yearly);
        assert_eq!(rule.interval, 2);
        assert_eq!(rule.count, Some(5));
        assert_eq!(
            rule.until,
            Some(Until::Utc("2026-12-31T23:59:59Z".parse().unwrap()))
        );
        assert_eq!(rule.by_weekday.len(), 2);
        assert_eq!(rule.by_weekday[0].weekday, Weekday::Friday);
        assert_eq!(rule.by_weekday[0].ordinal, Some(-1));
        assert_eq!(rule.by_weekday[1].ordinal, Some(2));
        assert_eq!(rule.by_month_day, vec![1, -1]);
        assert_eq!(rule.by_month, vec![3, 6]);
        assert_eq!(rule.by_set_pos, vec![1, -1]);
        assert_eq!(rule.week_start, Weekday::Sunday);
    }

    #[test]
    fn parses_until_variants() {
        let rule = parse_rrule("FREQ=DAILY;UNTIL=20261231").unwrap();
        assert_eq!(rule.until, Some(Until::Date(date(2026, 12, 31))));
        let rule = parse_rrule("FREQ=DAILY;UNTIL=20261231T101500").unwrap();
        assert_eq!(
            rule.until,
            Some(Until::Local(
                date(2026, 12, 31),
                Time::new(10, 15, 0, 0).unwrap()
            ))
        );
        let rule = parse_rrule("FREQ=DAILY;UNTIL=20261231T101500Z").unwrap();
        assert_eq!(
            rule.until,
            Some(Until::Utc("2026-12-31T10:15:00Z".parse().unwrap()))
        );
    }

    #[test]
    fn rejects_invalid_rule_parts() {
        let long = format!("FREQ=DAILY;X={}", "a".repeat(1024));
        assert_eq!(parse_rrule(&long).unwrap_err(), RecurrenceError::TooLong);
        assert_eq!(
            parse_rrule("FREQ=DAILY;INTERVAL").unwrap_err(),
            RecurrenceError::InvalidValue("missing =")
        );
        assert_eq!(
            parse_rrule("FREQ=DAILY;INTERVAL=x").unwrap_err(),
            RecurrenceError::InvalidValue("INTERVAL")
        );
        assert_eq!(
            parse_rrule("FREQ=DAILY;INTERVAL=1001").unwrap_err(),
            RecurrenceError::InvalidValue("INTERVAL")
        );
        assert_eq!(
            parse_rrule("FREQ=DAILY;COUNT=0").unwrap_err(),
            RecurrenceError::InvalidValue("COUNT")
        );
        assert_eq!(
            parse_rrule("FREQ=DAILY;COUNT=100001").unwrap_err(),
            RecurrenceError::InvalidValue("COUNT")
        );
        assert_eq!(
            parse_rrule("FREQ=DAILY;COUNT=x").unwrap_err(),
            RecurrenceError::InvalidValue("COUNT")
        );
        assert_eq!(
            parse_rrule("FREQ=DAILY;BYDAY=").unwrap_err(),
            RecurrenceError::InvalidWeekday
        );
        assert_eq!(
            parse_rrule("FREQ=DAILY;BYDAY=MO,").unwrap_err(),
            RecurrenceError::InvalidWeekday
        );
        assert_eq!(
            parse_rrule("FREQ=DAILY;BYDAY=0MO").unwrap_err(),
            RecurrenceError::InvalidWeekday
        );
        assert_eq!(
            parse_rrule("FREQ=DAILY;BYDAY=54MO").unwrap_err(),
            RecurrenceError::InvalidWeekday
        );
        assert_eq!(
            parse_rrule("FREQ=DAILY;BYDAY=XMO").unwrap_err(),
            RecurrenceError::InvalidWeekday
        );
        assert_eq!(
            parse_rrule("FREQ=DAILY;BYMONTHDAY=0").unwrap_err(),
            RecurrenceError::InvalidValue("BYMONTHDAY")
        );
        assert_eq!(
            parse_rrule("FREQ=DAILY;BYMONTHDAY=32").unwrap_err(),
            RecurrenceError::InvalidValue("BYMONTHDAY")
        );
        assert_eq!(
            parse_rrule("FREQ=DAILY;BYMONTHDAY=x").unwrap_err(),
            RecurrenceError::InvalidValue("BYMONTHDAY")
        );
        assert_eq!(
            parse_rrule("FREQ=DAILY;BYMONTH=0").unwrap_err(),
            RecurrenceError::InvalidValue("BYMONTH")
        );
        assert_eq!(
            parse_rrule("FREQ=DAILY;BYMONTH=13").unwrap_err(),
            RecurrenceError::InvalidValue("BYMONTH")
        );
        assert_eq!(
            parse_rrule("FREQ=DAILY;BYSETPOS=0").unwrap_err(),
            RecurrenceError::InvalidValue("BYSETPOS")
        );
        assert_eq!(
            parse_rrule("FREQ=DAILY;BYSETPOS=x").unwrap_err(),
            RecurrenceError::InvalidValue("BYSETPOS")
        );
        assert_eq!(
            parse_rrule("FREQ=DAILY;WKST=XX").unwrap_err(),
            RecurrenceError::InvalidWeekday
        );
        assert_eq!(
            parse_rrule("FREQ=DAILY;UNTIL=2026").unwrap_err(),
            RecurrenceError::InvalidUntil
        );
        assert_eq!(
            parse_rrule("FREQ=DAILY;UNTIL=20261231T1015").unwrap_err(),
            RecurrenceError::InvalidUntil
        );
        assert_eq!(
            parse_rrule("FREQ=DAILY;UNTIL=20261231T250000").unwrap_err(),
            RecurrenceError::InvalidUntil
        );
    }

    #[test]
    fn rejects_selector_lists_over_the_limit() {
        let many = |item: &str, count: usize| vec![item; count].join(",");
        assert_eq!(
            parse_rrule(&format!("FREQ=DAILY;BYDAY={}", many("MO", 33))).unwrap_err(),
            RecurrenceError::InvalidValue("BYDAY")
        );
        assert_eq!(
            parse_rrule(&format!("FREQ=DAILY;BYMONTHDAY={}", many("1", 65))).unwrap_err(),
            RecurrenceError::InvalidValue("BYMONTHDAY")
        );
        assert_eq!(
            parse_rrule(&format!("FREQ=DAILY;BYMONTH={}", many("1", 13))).unwrap_err(),
            RecurrenceError::InvalidValue("BYMONTH")
        );
        assert_eq!(
            parse_rrule(&format!("FREQ=DAILY;BYSETPOS={}", many("1", 65))).unwrap_err(),
            RecurrenceError::InvalidValue("BYSETPOS")
        );
    }

    #[test]
    fn expand_respects_anchor_and_limit() {
        let rule = parse_rrule("FREQ=DAILY;COUNT=5").unwrap();
        assert!(
            expand_dates(&rule, date(2026, 1, 2), None, date(2026, 1, 1))
                .unwrap()
                .is_empty()
        );
        let dates = expand_dates(&rule, date(2026, 1, 1), None, date(2026, 1, 2)).unwrap();
        assert_eq!(dates, vec![date(2026, 1, 1), date(2026, 1, 2)]);
        let rule = parse_rrule("FREQ=DAILY").unwrap();
        let dates = expand_dates(
            &rule,
            date(2026, 1, 1),
            Some(date(2026, 1, 3)),
            date(2026, 2, 1),
        )
        .unwrap();
        assert_eq!(
            dates,
            vec![date(2026, 1, 1), date(2026, 1, 2), date(2026, 1, 3)]
        );
    }

    #[test]
    fn expand_stops_at_local_until_date() {
        let rule = parse_rrule("FREQ=DAILY;UNTIL=20260103T090000").unwrap();
        let dates = expand_dates(&rule, date(2026, 1, 1), None, date(2026, 2, 1)).unwrap();
        assert_eq!(
            dates,
            vec![date(2026, 1, 1), date(2026, 1, 2), date(2026, 1, 3)]
        );
    }

    #[test]
    fn weekly_rule_respects_week_start() {
        // 2026-01-01 is a Thursday.
        let sunday_start = expand(
            "FREQ=WEEKLY;INTERVAL=2;BYDAY=SU;WKST=SU;COUNT=3",
            date(2026, 1, 1),
            date(2026, 3, 1),
        );
        assert_eq!(
            sunday_start,
            vec![date(2026, 1, 11), date(2026, 1, 25), date(2026, 2, 8)]
        );
        let monday_start = expand(
            "FREQ=WEEKLY;INTERVAL=2;BYDAY=SU;WKST=MO;COUNT=2",
            date(2026, 1, 1),
            date(2026, 3, 1),
        );
        assert_eq!(monday_start, vec![date(2026, 1, 4), date(2026, 1, 18)]);
    }

    #[test]
    fn monthly_rule_filters_by_month() {
        let dates = expand(
            "FREQ=MONTHLY;BYMONTH=3;COUNT=2",
            date(2026, 1, 15),
            date(2028, 12, 31),
        );
        assert_eq!(dates, vec![date(2026, 3, 15), date(2027, 3, 15)]);
    }

    #[test]
    fn monthly_by_month_day_intersects_by_day() {
        let dates = expand(
            "FREQ=MONTHLY;BYMONTHDAY=13;BYDAY=FR;COUNT=3",
            date(2026, 1, 1),
            date(2026, 12, 31),
        );
        assert_eq!(
            dates,
            vec![date(2026, 2, 13), date(2026, 3, 13), date(2026, 11, 13)]
        );
    }

    #[test]
    fn yearly_by_month_day_and_by_day() {
        // Second Sunday in May: Mother's Day.
        let dates = expand(
            "FREQ=YEARLY;BYMONTH=5;BYMONTHDAY=8,9,10,11,12,13,14;BYDAY=SU;COUNT=2",
            date(2026, 1, 1),
            date(2030, 12, 31),
        );
        assert_eq!(dates, vec![date(2026, 5, 10), date(2027, 5, 9)]);
    }

    #[test]
    fn yearly_by_day_ordinal_counts_across_the_year() {
        let dates = expand(
            "FREQ=YEARLY;BYDAY=1MO;COUNT=2",
            date(2026, 1, 1),
            date(2030, 12, 31),
        );
        assert_eq!(dates, vec![date(2026, 1, 5), date(2027, 1, 4)]);
    }

    #[test]
    fn yearly_by_month_lists_every_matching_weekday() {
        let dates = expand(
            "FREQ=YEARLY;BYMONTH=1;BYDAY=MO;COUNT=5",
            date(2026, 1, 1),
            date(2030, 12, 31),
        );
        assert_eq!(
            dates,
            vec![
                date(2026, 1, 5),
                date(2026, 1, 12),
                date(2026, 1, 19),
                date(2026, 1, 26),
                date(2027, 1, 4),
            ]
        );
    }

    #[test]
    fn apply_set_pos_skips_positions_outside_the_period() {
        let rule = parse_rrule("FREQ=MONTHLY;BYDAY=MO;BYSETPOS=10").unwrap();
        let mut candidates = vec![date(2026, 1, 5), date(2026, 1, 12)];
        apply_set_pos(&rule, &mut candidates);
        assert!(candidates.is_empty());
        let rule = parse_rrule("FREQ=MONTHLY;BYSETPOS=-1,1").unwrap();
        let mut candidates = vec![date(2026, 1, 12), date(2026, 1, 5)];
        apply_set_pos(&rule, &mut candidates);
        assert_eq!(candidates, vec![date(2026, 1, 5), date(2026, 1, 12)]);
    }
}
