//! Rust-side views of the Home page model, ready for Slint properties.

use glance_core::clock::{ClockModel, localize_digits};
use slint::SharedString;

use crate::sample::{self, CityMeta};

/// Split parts of a formatted clock for the two-line PhoneBox clock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClockParts {
    /// Padded two-digit hour.
    pub hh: String,
    /// Two-digit minute.
    pub mm: String,
    /// Lowercase am/pm, empty on a 24-hour clock.
    pub am_pm: String,
}

/// Slint-ready values for the Home page.
#[derive(Clone, Debug, PartialEq)]
pub struct HomeViewModel {
    /// Padded two-digit hour in Nepali digits.
    pub hh: SharedString,
    /// Two-digit minute in Nepali digits.
    pub mm: SharedString,
    /// Uppercase weekday.
    pub weekday: SharedString,
    /// Weekday as written in a sentence.
    pub day_name: SharedString,
    /// Day of month in Latin digits.
    pub day: SharedString,
    /// Day, month and year, such as "16 December 2026".
    pub date: SharedString,
    /// Uppercase month and Gregorian year with the `AD` era suffix.
    pub month_year: SharedString,
    /// Bikram Sambat day in Devanagari digits.
    pub np_day: SharedString,
    /// Bikram Sambat month and year in Nepali.
    pub np_month_year: SharedString,
    /// Current temperature in Nepali digits.
    pub temp: SharedString,
    /// Weather condition text.
    pub cond: SharedString,
    /// Weather mood key for the line icon.
    pub mood: SharedString,
    /// High/low line in Nepali digits.
    pub detail: SharedString,
}

/// Splits a formatted time into the two-line clock parts.
pub fn clock_parts(model: &ClockModel) -> ClockParts {
    let (hour, minute) = model.time.split_once(':').unwrap_or((&model.time, "00"));
    ClockParts {
        hh: hour.to_owned(),
        mm: minute.to_owned(),
        am_pm: model.am_pm.clone(),
    }
}

/// Converts a Home clock model and its sample weather into Slint values.
pub fn home_view(model: &ClockModel, meta: CityMeta) -> HomeViewModel {
    let parts = clock_parts(model);
    let ne = |text: &str| localize_digits(text, true);
    HomeViewModel {
        hh: SharedString::from(parts.hh),
        mm: SharedString::from(parts.mm),
        weekday: SharedString::from(model.weekday.to_uppercase()),
        day_name: SharedString::from(model.weekday.as_str()),
        day: SharedString::from(model.day.as_str()),
        date: SharedString::from(format!(
            "{} {} {}",
            model.day,
            model.month,
            model.year.trim_end_matches(" AD")
        )),
        month_year: SharedString::from(format!("{} {}", model.month.to_uppercase(), model.year)),
        np_day: SharedString::from(model.np_day.as_str()),
        np_month_year: SharedString::from(format!("{} {}", model.np_month, model.np_year)),
        temp: SharedString::from(format!("{}°", ne(&meta.temperature.to_string()))),
        cond: SharedString::from(sample::condition(meta.mood)),
        mood: SharedString::from(meta.mood),
        detail: SharedString::from(format!(
            "high {}°, low {}°",
            ne(&meta.high.to_string()),
            ne(&meta.low.to_string())
        )),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use glance_core::clock::ClockOptions;

    fn instant(text: &str) -> glance_core::Timestamp {
        text.parse().unwrap()
    }

    #[test]
    fn clock_parts_pads_hours_and_splits_minutes() {
        let options = ClockOptions {
            twelve_hour: true,
            nepali_digits: false,
        };
        let model =
            ClockModel::from_instant(instant("2026-12-16T12:09:00Z"), "Asia/Kathmandu", options)
                .unwrap();
        let parts = clock_parts(&model);
        assert_eq!(parts.hh, "05");
        assert_eq!(parts.mm, "54");
        assert_eq!(parts.am_pm, "pm");
    }

    #[test]
    fn home_view_localizes_time_and_weather_but_not_dates() {
        let options = ClockOptions {
            twelve_hour: true,
            nepali_digits: true,
        };
        let model =
            ClockModel::from_instant(instant("2026-12-16T12:09:00Z"), "Asia/Kathmandu", options)
                .unwrap();
        let view = home_view(&model, sample::home_meta());
        assert_eq!(view.hh.as_str(), "०५");
        assert_eq!(view.mm.as_str(), "५४");
        assert_eq!(view.weekday.as_str(), "WEDNESDAY");
        assert_eq!(view.day.as_str(), "16");
        assert_eq!(view.date.as_str(), format!("{} December 2026", view.day));
        assert_eq!(view.month_year.as_str(), "DECEMBER 2026 AD");
        assert_eq!(view.np_day.as_str(), "१");
        assert_eq!(view.np_month_year.as_str(), "पुष २०८३");
        assert_eq!(view.temp.as_str(), "१८°");
        assert_eq!(view.cond.as_str(), "Haze");
        assert_eq!(view.detail.as_str(), "high २१°, low ९°");
    }

    #[test]
    fn home_view_keeps_bikram_sambat_devanagari_with_nepali_digits_off() {
        let options = ClockOptions {
            twelve_hour: true,
            nepali_digits: false,
        };
        let model =
            ClockModel::from_instant(instant("2026-12-16T12:09:00Z"), "Asia/Kathmandu", options)
                .unwrap();
        let view = home_view(&model, sample::home_meta());
        assert_eq!(view.hh.as_str(), "05");
        assert_eq!(view.mm.as_str(), "54");
        assert_eq!(view.day.as_str(), "16");
        assert_eq!(view.month_year.as_str(), "DECEMBER 2026 AD");
        assert_eq!(view.np_month_year.as_str(), "पुष २०८३");
    }
}
