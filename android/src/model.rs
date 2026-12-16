//! Rust-side views of the core page models, ready for Slint properties.

use glance_core::clock::ClockModel;
use glance_core::world::{WorldModel, format_offset, mark_label};
use slint::SharedString;

/// Slint-ready texts for the Home clock.
#[derive(Clone, Debug, PartialEq)]
pub struct HomeViewModel {
    /// Large time text.
    pub time: SharedString,
    /// AM/PM text, empty on a 24-hour clock.
    pub am_pm: SharedString,
    /// Weekday and date text.
    pub date: SharedString,
}

/// Slint-ready fields for one city row.
#[derive(Clone, Debug, PartialEq)]
pub struct CityRowView {
    /// City display name.
    pub name: SharedString,
    /// Row number shown in the chip and dial mark, already localized.
    pub number: SharedString,
    /// City time text.
    pub time: SharedString,
    /// AM/PM text, empty on a 24-hour clock.
    pub am_pm: SharedString,
    /// Relative day label.
    pub day_label: SharedString,
    /// Difference from home.
    pub difference: SharedString,
    /// Day or night at the city.
    pub is_day: bool,
    /// Dial angle in degrees.
    pub angle: f32,
}

/// Slint-ready fields for one dial mark.
#[derive(Clone, Debug, PartialEq)]
pub struct MarkView {
    /// Dial angle in degrees.
    pub angle: f32,
    /// Lane, 0 outer to 2 inner.
    pub lane: u8,
    /// Row number or `+N`, already localized.
    pub label: SharedString,
    /// True when several cities share this mark.
    pub shared: bool,
    /// First city index for the city colour.
    pub city_index: usize,
}

/// Slint-ready view of the World clock model.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldViewModel {
    /// Shown home time.
    pub home_time: SharedString,
    /// Shown home AM/PM text, empty on a 24-hour clock.
    pub home_am_pm: SharedString,
    /// Home hand angle in degrees.
    pub home_angle: f32,
    /// Dial offset in minutes.
    pub dial_offset_minutes: i32,
    /// True when the dial is not showing now.
    pub dial_is_offset: bool,
    /// Formatted offset text, empty when not offset.
    pub offset_text: SharedString,
    /// City rows.
    pub cities: Vec<CityRowView>,
    /// Dial marks.
    pub marks: Vec<MarkView>,
}

/// Converts a clock model to Slint-ready properties.
pub fn home_view(model: &ClockModel) -> HomeViewModel {
    HomeViewModel {
        time: SharedString::from(model.time.as_str()),
        am_pm: SharedString::from(model.am_pm.as_str()),
        date: SharedString::from(model.date.as_str()),
    }
}

/// Converts a World clock model to Slint-ready properties.
pub fn world_view(model: &WorldModel, nepali_digits: bool) -> WorldViewModel {
    let cities = model
        .cities
        .iter()
        .enumerate()
        .map(|(index, city)| CityRowView {
            name: SharedString::from(city.name.as_str()),
            number: SharedString::from(mark_label(&[index], nepali_digits)),
            time: SharedString::from(city.time.as_str()),
            am_pm: SharedString::from(city.am_pm.as_str()),
            day_label: SharedString::from(city.day_label.as_str()),
            difference: SharedString::from(city.difference.as_str()),
            is_day: city.is_day,
            angle: city.angle as f32,
        })
        .collect();
    let marks = model
        .marks
        .iter()
        .map(|mark| MarkView {
            angle: mark.angle as f32,
            lane: mark.lane,
            label: SharedString::from(mark_label(&mark.cities, nepali_digits)),
            shared: mark.cities.len() > 1,
            city_index: mark.cities.first().copied().unwrap_or(0),
        })
        .collect();
    WorldViewModel {
        home_time: SharedString::from(model.home_time.as_str()),
        home_am_pm: SharedString::from(model.home_am_pm.as_str()),
        home_angle: model.home_angle as f32,
        dial_offset_minutes: model.dial_offset_minutes,
        dial_is_offset: model.dial_is_offset,
        offset_text: SharedString::from(format_offset(model.dial_offset_minutes, nepali_digits)),
        cities,
        marks,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use glance_core::clock::ClockOptions;
    use glance_core::world::City;

    fn instant(text: &str) -> glance_core::Timestamp {
        text.parse().unwrap()
    }

    #[test]
    fn home_view_copies_formatted_texts() {
        let options = ClockOptions {
            twelve_hour: true,
            nepali_digits: false,
        };
        let model =
            ClockModel::from_instant(instant("2026-01-15T15:05:00Z"), "UTC", options).unwrap();
        let view = home_view(&model);
        assert_eq!(view.time.as_str(), "3:05");
        assert_eq!(view.am_pm.as_str(), "PM");
        assert_eq!(view.date.as_str(), "Thursday, 15 January");
    }

    #[test]
    fn world_view_builds_rows_marks_and_offset_text() {
        let cities: Vec<City> = ["London", "London", "London", "London"]
            .iter()
            .map(|name| City {
                name: (*name).to_owned(),
                zone: "Europe/London".to_owned(),
            })
            .collect();
        let options = ClockOptions {
            twelve_hour: false,
            nepali_digits: false,
        };
        let model = WorldModel::from_instant(
            instant("2026-01-15T12:00:00Z"),
            "UTC",
            &cities,
            options,
            -765,
        )
        .unwrap();
        let view = world_view(&model, false);
        assert_eq!(view.home_time.as_str(), "23:15");
        assert_eq!(view.home_am_pm.as_str(), "");
        assert_eq!(view.home_angle, 348.75);
        assert_eq!(view.dial_offset_minutes, -765);
        assert!(view.dial_is_offset);
        assert_eq!(view.offset_text.as_str(), "\u{2212}12:45");
        assert_eq!(view.cities.len(), 4);
        assert_eq!(view.cities[0].number.as_str(), "1");
        assert_eq!(view.cities[0].day_label.as_str(), "Today");
        assert_eq!(view.cities[3].number.as_str(), "4");
        assert_eq!(view.marks.len(), 3);
        assert_eq!(view.marks[0].label.as_str(), "1");
        assert!(!view.marks[0].shared);
        assert_eq!(view.marks[2].label.as_str(), "+2");
        assert!(view.marks[2].shared);
    }

    #[test]
    fn nepali_mark_labels_and_offset_text() {
        let cities = [City {
            name: "Kathmandu".to_owned(),
            zone: "Asia/Kathmandu".to_owned(),
        }];
        let options = ClockOptions {
            twelve_hour: true,
            nepali_digits: true,
        };
        let model =
            WorldModel::from_instant(instant("2026-01-15T12:00:00Z"), "UTC", &cities, options, 75)
                .unwrap();
        let view = world_view(&model, true);
        assert_eq!(view.cities[0].number.as_str(), "१");
        assert_eq!(view.marks[0].label.as_str(), "१");
        assert_eq!(view.offset_text.as_str(), "+१:१५");
        assert_eq!(view.home_time.as_str(), "१:१५");
        assert_eq!(view.home_am_pm.as_str(), "PM");
    }
}
