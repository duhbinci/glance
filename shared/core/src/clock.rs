//! Clock page model: formatted time and date.

use jiff::civil::{DateTime, Weekday};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use nepdate::{Lang, NepaliDate};
use thiserror::Error;

/// Clock display choices: 12 or 24 hour, Latin or Nepali time digits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClockOptions {
    /// Show hours on a 12-hour clock with AM/PM.
    pub twelve_hour: bool,
    /// Use Devanagari digits for the time. Dates keep their own fixed digits:
    /// Gregorian dates are Latin with an `AD` year, Bikram Sambat dates are Devanagari.
    pub nepali_digits: bool,
}

/// Formatted clock texts for one moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClockModel {
    /// Time such as `14:05` or `02:05`.
    pub time: String,
    /// `am` or `pm` on a 12-hour clock, empty on a 24-hour clock.
    pub am_pm: String,
    /// Weekday and Gregorian date such as `Thursday, 15 January 2026 AD`.
    pub date: String,
    /// Weekday name such as `Thursday`.
    pub weekday: String,
    /// Day of the month in Latin digits.
    pub day: String,
    /// Month name such as `January`.
    pub month: String,
    /// Gregorian year in Latin digits with the `AD` era suffix.
    pub year: String,
    /// Bikram Sambat day in Devanagari digits.
    pub np_day: String,
    /// Bikram Sambat month name in Nepali.
    pub np_month: String,
    /// Bikram Sambat year in Devanagari digits.
    pub np_year: String,
    /// Time-of-day phase: `day`, `dawn`, `dusk` or `night`.
    pub phase: String,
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
        let date = local.date();
        let weekday = weekday_name(date.weekday()).to_owned();
        let month = month_name(date.month()).to_owned();
        // Gregorian dates keep Latin digits and the AD era whatever the time setting.
        let day = date.day().to_string();
        let year = format!("{} AD", date.year());
        let phase = match local.hour() {
            5..=6 => "dawn",
            7..=16 => "day",
            17..=18 => "dusk",
            _ => "night",
        };
        let (np_day, np_month, np_year) = match NepaliDate::try_from(date) {
            Ok(bs) => (
                Lang::Ne.digits(u32::from(bs.day()), 1).to_string(),
                bs.month().name(Lang::Ne).to_owned(),
                Lang::Ne.digits(u32::from(bs.year()), 1).to_string(),
            ),
            Err(_) => (String::new(), String::new(), String::new()),
        };
        Self {
            time,
            am_pm,
            date: format!("{weekday}, {day} {month} {year}"),
            weekday,
            day,
            month,
            year,
            np_day,
            np_month,
            np_year,
            phase: phase.to_owned(),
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
        let raw = format!("{hour:02}:{minute:02}");
        (
            localize_digits(&raw, options.nepali_digits),
            if is_pm { "pm" } else { "am" }.to_owned(),
        )
    } else {
        let raw = format!("{hour:02}:{minute:02}");
        (localize_digits(&raw, options.nepali_digits), String::new())
    }
}

fn weekday_name(weekday: Weekday) -> &'static str {
    match weekday {
        Weekday::Monday => "Monday",
        Weekday::Tuesday => "Tuesday",
        Weekday::Wednesday => "Wednesday",
        Weekday::Thursday => "Thursday",
        Weekday::Friday => "Friday",
        Weekday::Saturday => "Saturday",
        Weekday::Sunday => "Sunday",
    }
}

fn month_name(month: i8) -> &'static str {
    match month {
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
    }
}

/// Replaces Latin digits with Devanagari digits when enabled.
pub fn localize_digits(text: &str, nepali_digits: bool) -> String {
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
        assert_eq!(midnight.am_pm, "am");

        let noon =
            ClockModel::from_instant(instant("2026-01-15T12:00:00Z"), "UTC", TWELVE).unwrap();
        assert_eq!(noon.time, "12:00");
        assert_eq!(noon.am_pm, "pm");

        let afternoon =
            ClockModel::from_instant(instant("2026-01-15T15:05:00Z"), "UTC", TWELVE).unwrap();
        assert_eq!(afternoon.time, "03:05");
        assert_eq!(afternoon.am_pm, "pm");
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

    const NEPALI: ClockOptions = ClockOptions {
        twelve_hour: true,
        nepali_digits: true,
    };

    fn devanagari_digits(text: &str) -> bool {
        !text.is_empty() && text.chars().all(|c| ('०'..='९').contains(&c))
    }

    #[test]
    fn time_digits_follow_the_nepali_setting() {
        let nepali =
            ClockModel::from_instant(instant("2026-01-15T15:05:00Z"), "UTC", NEPALI).unwrap();
        assert_eq!(nepali.time, "०३:०५");

        let latin =
            ClockModel::from_instant(instant("2026-01-15T15:05:00Z"), "UTC", TWELVE).unwrap();
        assert_eq!(latin.time, "03:05");

        let nepali_24 = ClockModel::from_instant(
            instant("2026-01-15T23:05:00Z"),
            "UTC",
            ClockOptions {
                twelve_hour: false,
                nepali_digits: true,
            },
        )
        .unwrap();
        assert_eq!(nepali_24.time, "२३:०५");
    }

    #[test]
    fn gregorian_date_is_latin_with_ad_even_when_nepali_digits_are_on() {
        let model =
            ClockModel::from_instant(instant("2026-01-15T15:05:00Z"), "UTC", NEPALI).unwrap();
        assert_eq!(model.weekday, "Thursday");
        assert_eq!(model.month, "January");
        assert_eq!(model.day, "15");
        assert_eq!(model.year, "2026 AD");
        assert_eq!(model.date, "Thursday, 15 January 2026 AD");
    }

    #[test]
    fn bikram_sambat_date_is_devanagari_even_when_nepali_digits_are_off() {
        let model = ClockModel::from_instant(
            instant("2026-12-16T12:09:00Z"),
            "Asia/Kathmandu",
            TWENTY_FOUR,
        )
        .unwrap();
        assert_eq!(model.np_month, "पुष");
        assert_eq!(model.np_year, "२०८३");
        assert!(
            devanagari_digits(&model.np_day),
            "np_day was {}",
            model.np_day
        );
    }

    #[test]
    fn date_text_uses_weekday_month_and_ad_year() {
        let model =
            ClockModel::from_instant(instant("2026-01-15T08:30:00Z"), "UTC", TWENTY_FOUR).unwrap();
        assert_eq!(model.date, "Thursday, 15 January 2026 AD");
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
