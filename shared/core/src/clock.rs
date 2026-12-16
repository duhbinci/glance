//! Clock page model: formatted time and date.

use jiff::civil::{Date, DateTime, Weekday};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use thiserror::Error;

/// Clock display choices: 12 or 24 hour, Latin or Nepali digits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClockOptions {
    /// Show hours on a 12-hour clock with AM/PM.
    pub twelve_hour: bool,
    /// Use Devanagari digits for numbers.
    pub nepali_digits: bool,
}

/// Formatted clock texts for one moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClockModel {
    /// Time such as `14:05` or `2:05`.
    pub time: String,
    /// `AM` or `PM` on a 12-hour clock, empty on a 24-hour clock.
    pub am_pm: String,
    /// Weekday and date such as `Thursday, 15 January`.
    pub date: String,
}

/// Errors while building a clock model.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ClockError {
    /// The zone name was not found in the time zone database.
    #[error("unknown time zone: {zone}")]
    UnknownZone { zone: String },
}

impl ClockModel {
    /// Builds the clock for an instant in the named time zone.
    pub fn from_instant(
        instant: Timestamp,
        zone: &str,
        options: ClockOptions,
    ) -> Result<Self, ClockError> {
        let time_zone = TimeZone::get(zone).map_err(|_| ClockError::UnknownZone {
            zone: zone.to_owned(),
        })?;
        let local = instant.to_zoned_datetime(time_zone);
        Ok(Self::from_local(&local, options))
    }

    pub(crate) fn from_local(local: &ZonedDateTime, options: ClockOptions) -> Self {
        let (time, am_pm) = format_time(local.datetime(), options);
        Self {
            time,
            am_pm,
            date: format_date(local.date(), options.nepali_digits),
        }
    }
}

pub(crate) fn format_time(local: DateTime, options: ClockOptions) -> (String, String) {
    let hour = local.hour();
    let minute = local.minute();
    if options.twelve_hour {
        let (hour, is_pm) = match hour {
            0 => (12, false),
            1..=11 => (hour, false),
            12 => (12, true),
            _ => (hour - 12, true),
        };
        let raw = format!("{hour}:{minute:02}");
        (
            localize_digits(&raw, options.nepali_digits),
            if is_pm { "PM" } else { "AM" }.to_owned(),
        )
    } else {
        let raw = format!("{hour:02}:{minute:02}");
        (localize_digits(&raw, options.nepali_digits), String::new())
    }
}

pub(crate) fn format_date(date: Date, nepali_digits: bool) -> String {
    let weekday = match date.weekday() {
        Weekday::Monday => "Monday",
        Weekday::Tuesday => "Tuesday",
        Weekday::Wednesday => "Wednesday",
        Weekday::Thursday => "Thursday",
        Weekday::Friday => "Friday",
        Weekday::Saturday => "Saturday",
        Weekday::Sunday => "Sunday",
    };
    let month = match date.month() {
        1 => "January",
        2 => "February",
        3 => "March",
        4 => "April",
        5 => "May",
        6 => "June",
        7 => "July",
        8 => "August",
        9 => "September",
        10 => "October",
        11 => "November",
        _ => "December",
    };
    let day = localize_digits(&date.day().to_string(), nepali_digits);
    format!("{weekday}, {day} {month}")
}

pub(crate) fn localize_digits(text: &str, nepali_digits: bool) -> String {
    if !nepali_digits {
        return text.to_owned();
    }
    text.chars()
        .map(|c| match c {
            '0' => '०',
            '1' => '१',
            '2' => '२',
            '3' => '३',
            '4' => '४',
            '5' => '५',
            '6' => '६',
            '7' => '७',
            '8' => '८',
            '9' => '९',
            other => other,
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const TWELVE: ClockOptions = ClockOptions {
        twelve_hour: true,
        nepali_digits: false,
    };
    const TWENTY_FOUR: ClockOptions = ClockOptions {
        twelve_hour: false,
        nepali_digits: false,
    };

    fn instant(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    #[test]
    fn twelve_hour_midnight_and_noon() {
        let midnight =
            ClockModel::from_instant(instant("2026-01-15T00:00:00Z"), "UTC", TWELVE).unwrap();
        assert_eq!(midnight.time, "12:00");
        assert_eq!(midnight.am_pm, "AM");

        let noon =
            ClockModel::from_instant(instant("2026-01-15T12:00:00Z"), "UTC", TWELVE).unwrap();
        assert_eq!(noon.time, "12:00");
        assert_eq!(noon.am_pm, "PM");

        let afternoon =
            ClockModel::from_instant(instant("2026-01-15T15:05:00Z"), "UTC", TWELVE).unwrap();
        assert_eq!(afternoon.time, "3:05");
        assert_eq!(afternoon.am_pm, "PM");
    }

    #[test]
    fn twenty_four_hour_midnight_and_noon() {
        let midnight =
            ClockModel::from_instant(instant("2026-01-15T00:00:00Z"), "UTC", TWENTY_FOUR).unwrap();
        assert_eq!(midnight.time, "00:00");
        assert_eq!(midnight.am_pm, "");

        let noon =
            ClockModel::from_instant(instant("2026-01-15T12:00:00Z"), "UTC", TWENTY_FOUR).unwrap();
        assert_eq!(noon.time, "12:00");
        assert_eq!(noon.am_pm, "");

        let evening =
            ClockModel::from_instant(instant("2026-01-15T23:05:00Z"), "UTC", TWENTY_FOUR).unwrap();
        assert_eq!(evening.time, "23:05");
    }

    #[test]
    fn nepali_digits_apply_to_numbers_only() {
        let options = ClockOptions {
            twelve_hour: true,
            nepali_digits: true,
        };
        let model =
            ClockModel::from_instant(instant("2026-01-15T15:05:00Z"), "UTC", options).unwrap();
        assert_eq!(model.time, "३:०५");
        assert_eq!(model.am_pm, "PM");
        assert_eq!(model.date, "Thursday, १५ January");
    }

    #[test]
    fn date_text_uses_weekday_and_month_name() {
        let model =
            ClockModel::from_instant(instant("2026-01-15T08:30:00Z"), "UTC", TWENTY_FOUR).unwrap();
        assert_eq!(model.date, "Thursday, 15 January");
        assert_eq!(model.time, "08:30");
    }

    #[test]
    fn unknown_zone_is_an_error_naming_the_zone() {
        let error =
            ClockModel::from_instant(Timestamp::UNIX_EPOCH, "Mars/Olympus", TWELVE).unwrap_err();
        assert_eq!(
            error,
            ClockError::UnknownZone {
                zone: "Mars/Olympus".to_owned()
            }
        );
        assert_eq!(error.to_string(), "unknown time zone: Mars/Olympus");
    }
}
