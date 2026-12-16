//! World clock page model: city times, day labels, differences and dial angles.

use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};
use thiserror::Error;

use crate::clock::{ClockModel, ClockOptions, format_time, localize_digits};

/// Highest allowed dial offset in minutes: 24 hours each way.
pub const MAX_OFFSET_MINUTES: i32 = 24 * 60;

/// Dial offset step in minutes.
pub const OFFSET_STEP_MINUTES: i32 = 15;

/// Number of lanes for city marks on the dial.
pub const MARK_LANE_COUNT: usize = 3;

/// Minimum circular distance in degrees between marks sharing a lane.
pub const MARK_MIN_SEPARATION_DEGREES: f64 = 16.0;

/// A city shown on the World clock page with its IANA time zone name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct City {
    /// Display name.
    pub name: String,
    /// IANA time zone name such as `Europe/London`.
    pub zone: String,
}

/// Formatted model for one city at the shown moment.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldCity {
    /// Display name.
    pub name: String,
    /// Time such as `14:05` or `2:05`.
    pub time: String,
    /// `am` or `pm` on a 12-hour clock, empty on a 24-hour clock.
    pub am_pm: String,
    /// Day relative to the home date, such as `Today`, `Tomorrow` or `In 2 days`.
    pub day_label: String,
    /// Difference from home such as `+5:45`, `−3` or `Same time`.
    pub difference: String,
    /// Difference from home in minutes, positive when ahead.
    pub difference_minutes: i32,
    /// True from 06:00 up to 18:00 local time.
    pub is_day: bool,
    /// Degrees clockwise from midnight at the bottom of the 24-hour dial.
    pub angle: f64,
}

/// A dial mark shared by one or more cities.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldMark {
    /// Degrees clockwise from midnight at the bottom of the dial.
    pub angle: f64,
    /// Lane, 0 (outer) to 2 (inner).
    pub lane: u8,
    /// Indexes into [`WorldModel::cities`] in row order.
    pub cities: Vec<usize>,
}

/// Formatted model for the World clock page.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldModel {
    /// City rows in the order given.
    pub cities: Vec<WorldCity>,
    /// Dial marks in creation order; every city is in exactly one mark.
    pub marks: Vec<WorldMark>,
    /// Home time at the shown moment.
    pub home_time: String,
    /// `am` or `pm` on a 12-hour clock, empty on a 24-hour clock.
    pub home_am_pm: String,
    /// Home angle on the 24-hour dial, in degrees clockwise from midnight.
    pub home_angle: f64,
    /// Dial offset applied to the shown moment, in minutes.
    pub dial_offset_minutes: i32,
    /// True when the dial is showing a time other than the instant given.
    pub dial_is_offset: bool,
}

/// Errors while building the World clock model.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum WorldError {
    /// The zone name was not found in the time zone database.
    #[error("unknown time zone: {zone}")]
    UnknownZone { zone: String },
    /// The dial offset was out of range or not on a 15-minute step.
    #[error("dial offset must be a 15-minute step between -1440 and 1440 minutes, got {minutes}")]
    InvalidOffset { minutes: i32 },
    /// Adding the dial offset moved the moment outside the supported range.
    #[error("the shown time is out of range")]
    TimeOutOfRange,
}

/// Rounds a proposed offset to the nearest 15-minute step and clamps it to 24 hours each way.
pub fn snap_offset(minutes: f64) -> i32 {
    let stepped = (minutes / f64::from(OFFSET_STEP_MINUTES)).round() as i32 * OFFSET_STEP_MINUTES;
    stepped.clamp(-MAX_OFFSET_MINUTES, MAX_OFFSET_MINUTES)
}

/// Builds the dial marks for city angles in row order.
///
/// A city takes the first lane whose marks are all at least 16 degrees away around
/// the circle. If no lane is free, it joins the nearest mark in lane 2.
pub fn assign_marks(angles: &[f64]) -> Vec<WorldMark> {
    let mut marks: Vec<WorldMark> = Vec::with_capacity(angles.len());
    for (city, &angle) in angles.iter().enumerate() {
        let free_lane = (0..MARK_LANE_COUNT).find(|&lane| {
            marks
                .iter()
                .filter(|mark| mark.lane as usize == lane)
                .all(|mark| circular_distance(angle, mark.angle) >= MARK_MIN_SEPARATION_DEGREES)
        });
        if let Some(lane) = free_lane {
            marks.push(WorldMark {
                angle,
                lane: lane as u8,
                cities: vec![city],
            });
        } else if let Some(nearest) = nearest_mark_in_lane(&mut marks, angle, MARK_LANE_COUNT - 1) {
            nearest.cities.push(city);
        } else {
            // Unreachable because a blocked lane has a mark; keep the city visible anyway.
            marks.push(WorldMark {
                angle,
                lane: (MARK_LANE_COUNT - 1) as u8,
                cities: vec![city],
            });
        }
    }
    marks
}

fn nearest_mark_in_lane(
    marks: &mut [WorldMark],
    angle: f64,
    lane: usize,
) -> Option<&mut WorldMark> {
    let mut best: Option<(usize, f64)> = None;
    for (index, mark) in marks.iter().enumerate() {
        if mark.lane as usize != lane {
            continue;
        }
        let distance = circular_distance(angle, mark.angle);
        if best.is_none_or(|(_, best_distance)| distance < best_distance) {
            best = Some((index, distance));
        }
    }
    let (index, _) = best?;
    marks.get_mut(index)
}

/// Returns the text inside a mark: the row number for one city, or `+N` for several.
pub fn mark_label(cities: &[usize], nepali_digits: bool) -> String {
    if cities.len() == 1 {
        let number = cities.first().map_or(1, |&index| index.saturating_add(1));
        localize_digits(&number.to_string(), nepali_digits)
    } else {
        let count = localize_digits(&cities.len().to_string(), nepali_digits);
        format!("+{count}")
    }
}

fn circular_distance(first: f64, second: f64) -> f64 {
    let difference = (first - second).rem_euclid(360.0);
    difference.min(360.0 - difference)
}

impl WorldModel {
    /// Builds the World clock model for an instant, home zone, cities, options and dial offset.
    pub fn from_instant(
        instant: Timestamp,
        home_zone: &str,
        cities: &[City],
        options: ClockOptions,
        offset_minutes: i32,
    ) -> Result<Self, WorldError> {
        validate_offset(offset_minutes)?;

        let home_time_zone = load_zone(home_zone)?;
        let shown = instant
            .checked_add(i64::from(offset_minutes).minutes())
            .map_err(|_| WorldError::TimeOutOfRange)?;
        let home_local = shown.to_zoned_datetime(home_time_zone.clone());
        let home_clock = ClockModel::from_local(&home_local, options);
        let home_offset_seconds = home_local.offset().seconds();
        let home_date = home_local.date();
        let home_angle = dial_angle(home_local.hour(), home_local.minute());

        let mut pending = Vec::with_capacity(cities.len());
        for city in cities {
            let time_zone = load_zone(&city.zone)?;
            let local = shown.to_zoned_datetime(time_zone);
            let (time, am_pm) = format_time(local.datetime(), options);
            let date = local.date();
            let day_difference = home_date
                .until(date)
                .map_err(|_| WorldError::TimeOutOfRange)?
                .get_days();
            let day_label = format_day_label(day_difference, options.nepali_digits);
            let difference_minutes =
                (local.offset().seconds() - home_offset_seconds).div_euclid(60);
            let hour = local.hour();
            pending.push(WorldCity {
                name: city.name.clone(),
                time,
                am_pm,
                day_label,
                difference: format_difference(difference_minutes, options.nepali_digits),
                difference_minutes,
                is_day: (6..18).contains(&hour),
                angle: dial_angle(local.hour(), local.minute()),
            });
        }

        let angles: Vec<f64> = pending.iter().map(|city| city.angle).collect();
        let marks = assign_marks(&angles);

        Ok(Self {
            cities: pending,
            marks,
            home_time: home_clock.time,
            home_am_pm: home_clock.am_pm,
            home_angle,
            dial_offset_minutes: offset_minutes,
            dial_is_offset: offset_minutes != 0,
        })
    }
}

/// Checks that a dial offset is on a 15-minute step and within 24 hours each way.
pub fn validate_offset(minutes: i32) -> Result<(), WorldError> {
    if !(-MAX_OFFSET_MINUTES..=MAX_OFFSET_MINUTES).contains(&minutes)
        || minutes % OFFSET_STEP_MINUTES != 0
    {
        return Err(WorldError::InvalidOffset { minutes });
    }
    Ok(())
}

fn load_zone(zone: &str) -> Result<TimeZone, WorldError> {
    TimeZone::get(zone).map_err(|_| WorldError::UnknownZone {
        zone: zone.to_owned(),
    })
}

fn format_day_label(day_difference: i32, nepali_digits: bool) -> String {
    match day_difference {
        0 => "Today".to_owned(),
        1 => "Tomorrow".to_owned(),
        -1 => "Yesterday".to_owned(),
        days if days > 1 => {
            format!(
                "In {} days",
                localize_digits(&days.to_string(), nepali_digits)
            )
        }
        days => {
            let ago = days.saturating_abs();
            format!(
                "{} days ago",
                localize_digits(&ago.to_string(), nepali_digits)
            )
        }
    }
}

fn format_difference(minutes: i32, nepali_digits: bool) -> String {
    if minutes == 0 {
        return "Same time".to_owned();
    }
    let sign = if minutes > 0 { '+' } else { '\u{2212}' };
    let absolute = minutes.unsigned_abs();
    let hours = absolute / 60;
    let minutes_part = absolute % 60;
    let raw = if minutes_part == 0 {
        format!("{sign}{hours}")
    } else {
        format!("{sign}{hours}:{minutes_part:02}")
    };
    localize_digits(&raw, nepali_digits)
}

/// Formats a non-zero dial offset for the dial centre, such as `+1:15` or `\u{2212}12:45`.
pub fn format_offset(minutes: i32, nepali_digits: bool) -> String {
    if minutes == 0 {
        return String::new();
    }
    let sign = if minutes > 0 { '+' } else { '\u{2212}' };
    let absolute = minutes.unsigned_abs();
    let hours = absolute / 60;
    let minutes_part = absolute % 60;
    let raw = format!("{sign}{hours}:{minutes_part:02}");
    localize_digits(&raw, nepali_digits)
}

/// Degrees clockwise from midnight at the bottom of the 24-hour dial.
fn dial_angle(hour: i8, minute: i8) -> f64 {
    let minutes_since_midnight = f64::from(hour) * 60.0 + f64::from(minute);
    (minutes_since_midnight / 1440.0 * 360.0).rem_euclid(360.0)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const OPTIONS: ClockOptions = ClockOptions {
        twelve_hour: false,
        nepali_digits: false,
    };

    fn instant(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn city(name: &str, zone: &str) -> City {
        City {
            name: name.to_owned(),
            zone: zone.to_owned(),
        }
    }

    fn build(
        at: &str,
        home_zone: &str,
        cities: &[City],
        offset: i32,
    ) -> Result<WorldModel, WorldError> {
        WorldModel::from_instant(instant(at), home_zone, cities, OPTIONS, offset)
    }

    #[test]
    fn day_labels_cross_midnight_both_ways() {
        let cities = [
            city("Ahead", "Asia/Tokyo"),
            city("Behind", "America/New_York"),
        ];
        let model = build("2026-01-15T20:00:00Z", "UTC", &cities, 0).unwrap();
        assert_eq!(model.cities[0].day_label, "Tomorrow");
        assert_eq!(model.cities[1].day_label, "Today");

        let model = build("2026-01-15T04:00:00Z", "UTC", &cities, 0).unwrap();
        assert_eq!(model.cities[0].day_label, "Today");
        assert_eq!(model.cities[1].day_label, "Yesterday");
    }

    #[test]
    fn differences_positive_fractional_negative_and_zero() {
        let cities = [
            city("Kathmandu", "Asia/Kathmandu"),
            city("New York", "America/New_York"),
            city("London", "Europe/London"),
        ];
        let model = build("2026-01-15T12:00:00Z", "UTC", &cities, 0).unwrap();
        assert_eq!(model.cities[0].difference, "+5:45");
        assert_eq!(model.cities[0].time, "17:45");
        assert_eq!(model.cities[1].difference, "\u{2212}5");
        assert_eq!(model.cities[1].time, "07:00");
        assert_eq!(model.cities[2].difference, "Same time");
        assert_eq!(model.cities[2].time, "12:00");
    }

    #[test]
    fn daylight_saving_changes_difference_and_time() {
        let cities = [city("New York", "America/New_York")];
        let winter = build("2026-01-15T12:00:00Z", "UTC", &cities, 0).unwrap();
        assert_eq!(winter.cities[0].difference, "\u{2212}5");
        assert_eq!(winter.cities[0].time, "07:00");

        let summer = build("2026-07-15T12:00:00Z", "UTC", &cities, 0).unwrap();
        assert_eq!(summer.cities[0].difference, "\u{2212}4");
        assert_eq!(summer.cities[0].time, "08:00");
    }

    #[test]
    fn is_day_runs_from_six_to_eighteen() {
        let cities = [city("London", "Europe/London")];
        let before = build("2026-01-15T05:59:00Z", "UTC", &cities, 0).unwrap();
        assert!(!before.cities[0].is_day);
        let start = build("2026-01-15T06:00:00Z", "UTC", &cities, 0).unwrap();
        assert!(start.cities[0].is_day);
        let end = build("2026-01-15T17:59:00Z", "UTC", &cities, 0).unwrap();
        assert!(end.cities[0].is_day);
        let night = build("2026-01-15T18:00:00Z", "UTC", &cities, 0).unwrap();
        assert!(!night.cities[0].is_day);
    }

    #[test]
    fn dial_angles_at_0_6_12_and_18_hours() {
        let cities = [city("London", "Europe/London")];
        let cases = [
            ("2026-01-15T00:00:00Z", 0.0),
            ("2026-01-15T06:00:00Z", 90.0),
            ("2026-01-15T12:00:00Z", 180.0),
            ("2026-01-15T18:00:00Z", 270.0),
        ];
        for (at, expected) in cases {
            let model = build(at, "UTC", &cities, 0).unwrap();
            assert!(
                (model.cities[0].angle - expected).abs() < 1e-9,
                "{at}: got {}",
                model.cities[0].angle
            );
        }
    }

    #[test]
    fn dial_angle_follows_minutes() {
        let cities = [city("London", "Europe/London")];
        let model = build("2026-01-15T03:00:00Z", "UTC", &cities, 0).unwrap();
        assert!((model.cities[0].angle - 45.0).abs() < 1e-9);
    }

    #[test]
    fn offset_shifts_shown_time_and_reports_offset() {
        let cities = [city("Kathmandu", "Asia/Kathmandu")];
        let model = build("2026-01-15T12:00:00Z", "UTC", &cities, 75).unwrap();
        assert_eq!(model.home_time, "13:15");
        assert!(model.dial_is_offset);
        assert_eq!(model.dial_offset_minutes, 75);
        assert_eq!(model.cities[0].time, "19:00");

        let now = build("2026-01-15T12:00:00Z", "UTC", &cities, 0).unwrap();
        assert!(!now.dial_is_offset);
        assert_eq!(now.dial_offset_minutes, 0);
        assert_eq!(now.cities[0].time, "17:45");
    }

    #[test]
    fn offset_limits_and_steps() {
        let cities = [city("London", "Europe/London")];
        assert!(build("2026-01-15T12:00:00Z", "UTC", &cities, 1440).is_ok());
        assert!(build("2026-01-15T12:00:00Z", "UTC", &cities, -1440).is_ok());
        assert_eq!(
            build("2026-01-15T12:00:00Z", "UTC", &cities, 1455).unwrap_err(),
            WorldError::InvalidOffset { minutes: 1455 }
        );
        assert_eq!(
            build("2026-01-15T12:00:00Z", "UTC", &cities, -1455).unwrap_err(),
            WorldError::InvalidOffset { minutes: -1455 }
        );
        assert_eq!(
            build("2026-01-15T12:00:00Z", "UTC", &cities, 5).unwrap_err(),
            WorldError::InvalidOffset { minutes: 5 }
        );
        assert_eq!(
            build("2026-01-15T12:00:00Z", "UTC", &cities, 20).unwrap_err(),
            WorldError::InvalidOffset { minutes: 20 }
        );
    }

    #[test]
    fn snap_offset_rounds_to_steps_and_clamps() {
        assert_eq!(snap_offset(0.0), 0);
        assert_eq!(snap_offset(7.4), 0);
        assert_eq!(snap_offset(7.5), 15);
        assert_eq!(snap_offset(-7.5), -15);
        assert_eq!(snap_offset(1439.0), 1440);
        assert_eq!(snap_offset(5000.0), 1440);
        assert_eq!(snap_offset(-5000.0), -1440);
    }

    #[test]
    fn unknown_zone_is_an_error_naming_the_zone() {
        let cities = [city("Nowhere", "Mars/Olympus")];
        let error = build("2026-01-15T12:00:00Z", "UTC", &cities, 0).unwrap_err();
        assert_eq!(
            error,
            WorldError::UnknownZone {
                zone: "Mars/Olympus".to_owned()
            }
        );
        assert_eq!(error.to_string(), "unknown time zone: Mars/Olympus");

        let error = build("2026-01-15T12:00:00Z", "Mars/Olympus", &cities, 0).unwrap_err();
        assert_eq!(
            error,
            WorldError::UnknownZone {
                zone: "Mars/Olympus".to_owned()
            }
        );
    }

    #[test]
    fn nepali_digits_apply_to_world_numbers() {
        let options = ClockOptions {
            twelve_hour: true,
            nepali_digits: true,
        };
        let cities = [city("Kathmandu", "Asia/Kathmandu")];
        let model =
            WorldModel::from_instant(instant("2026-01-15T12:00:00Z"), "UTC", &cities, options, 0)
                .unwrap();
        assert_eq!(model.home_time, "१२:००");
        assert_eq!(model.home_am_pm, "pm");
        assert_eq!(model.cities[0].time, "०५:४५");
        assert_eq!(model.cities[0].am_pm, "pm");
        assert_eq!(model.cities[0].difference, "+५:४५");
    }

    #[test]
    fn marks_separate_equal_angles() {
        let marks = assign_marks(&[90.0, 90.0, 90.0]);
        assert_eq!(
            marks,
            vec![
                WorldMark {
                    angle: 90.0,
                    lane: 0,
                    cities: vec![0]
                },
                WorldMark {
                    angle: 90.0,
                    lane: 1,
                    cities: vec![1]
                },
                WorldMark {
                    angle: 90.0,
                    lane: 2,
                    cities: vec![2]
                },
            ]
        );
    }

    #[test]
    fn marks_wrap_around_zero() {
        let marks = assign_marks(&[359.0, 1.0]);
        assert_eq!(
            marks,
            vec![
                WorldMark {
                    angle: 359.0,
                    lane: 0,
                    cities: vec![0]
                },
                WorldMark {
                    angle: 1.0,
                    lane: 1,
                    cities: vec![1]
                },
            ]
        );
    }

    #[test]
    fn marks_allow_exactly_sixteen_degrees_apart_in_one_lane() {
        let marks = assign_marks(&[10.0, 26.0]);
        assert_eq!(
            marks,
            vec![
                WorldMark {
                    angle: 10.0,
                    lane: 0,
                    cities: vec![0]
                },
                WorldMark {
                    angle: 26.0,
                    lane: 0,
                    cities: vec![1]
                },
            ]
        );
    }

    #[test]
    fn marks_join_a_shared_mark_for_four_to_seven_cities() {
        for count in 4..=7 {
            let angles = vec![90.0; count];
            let marks = assign_marks(&angles);
            assert_eq!(marks.len(), 3, "{count} cities");
            assert_eq!(
                marks[0],
                WorldMark {
                    angle: 90.0,
                    lane: 0,
                    cities: vec![0]
                }
            );
            assert_eq!(
                marks[1],
                WorldMark {
                    angle: 90.0,
                    lane: 1,
                    cities: vec![1]
                }
            );
            let expected_cities: Vec<usize> = (2..count).collect();
            assert_eq!(
                marks[2],
                WorldMark {
                    angle: 90.0,
                    lane: 2,
                    cities: expected_cities
                }
            );
        }
    }

    #[test]
    fn marks_join_nearest_mark_in_lane_two() {
        let marks = assign_marks(&[90.0, 92.0, 94.0, 200.0, 202.0, 204.0, 205.0]);
        assert_eq!(marks.len(), 6);
        assert_eq!(
            marks[5],
            WorldMark {
                angle: 204.0,
                lane: 2,
                cities: vec![5, 6]
            }
        );
    }

    #[test]
    fn every_city_is_in_one_mark_and_lanes_are_separated() {
        let angles = [0.0, 3.0, 359.0, 90.0, 92.0, 96.0, 180.0, 185.0, 200.0];
        let marks = assign_marks(&angles);
        let mut seen: Vec<usize> = marks
            .iter()
            .flat_map(|mark| mark.cities.iter().copied())
            .collect();
        seen.sort_unstable();
        assert_eq!(seen, (0..angles.len()).collect::<Vec<_>>());

        for lane in 0..MARK_LANE_COUNT {
            let in_lane: Vec<&WorldMark> = marks
                .iter()
                .filter(|mark| mark.lane as usize == lane)
                .collect();
            for (index, first) in in_lane.iter().enumerate() {
                for second in &in_lane[index + 1..] {
                    assert!(
                        circular_distance(first.angle, second.angle) >= MARK_MIN_SEPARATION_DEGREES,
                        "lane {lane} marks too close: {} and {}",
                        first.angle,
                        second.angle
                    );
                }
            }
        }
        let total: usize = marks.iter().map(|mark| mark.cities.len()).sum();
        assert_eq!(total, angles.len());
    }

    #[test]
    fn day_labels_include_two_day_difference_both_ways() {
        let city_home = city("Kiritimati", "Pacific/Kiritimati");
        let city_far = city("Pago Pago", "Pacific/Pago_Pago");
        let at = instant("2026-01-16T10:30:00Z");

        let ahead = WorldModel::from_instant(
            at,
            "Pacific/Pago_Pago",
            std::slice::from_ref(&city_home),
            OPTIONS,
            0,
        )
        .unwrap();
        assert_eq!(ahead.cities[0].day_label, "In 2 days");

        let behind =
            WorldModel::from_instant(at, "Pacific/Kiritimati", &[city_far], OPTIONS, 0).unwrap();
        assert_eq!(behind.cities[0].day_label, "2 days ago");

        let nepali = ClockOptions {
            twelve_hour: false,
            nepali_digits: true,
        };
        let ahead_nepali =
            WorldModel::from_instant(at, "Pacific/Pago_Pago", &[city_home], nepali, 0).unwrap();
        assert_eq!(ahead_nepali.cities[0].day_label, "In २ days");
        let behind_city = city("Pago Pago", "Pacific/Pago_Pago");
        let behind_nepali =
            WorldModel::from_instant(at, "Pacific/Kiritimati", &[behind_city], nepali, 0).unwrap();
        assert_eq!(behind_nepali.cities[0].day_label, "२ days ago");
    }

    #[test]
    fn home_angle_matches_shown_home_time() {
        let cities = [city("London", "Europe/London")];
        let model = build("2026-01-15T12:00:00Z", "UTC", &cities, 0).unwrap();
        assert!((model.home_angle - 180.0).abs() < 1e-9);
        let shifted = build("2026-01-15T12:00:00Z", "UTC", &cities, 75).unwrap();
        assert!((shifted.home_angle - 198.75).abs() < 1e-9);
    }

    #[test]
    fn offset_text_uses_unicode_minus_and_nepali_digits() {
        assert_eq!(format_offset(75, false), "+1:15");
        assert_eq!(format_offset(-765, false), "\u{2212}12:45");
        assert_eq!(format_offset(1425, false), "+23:45");
        assert_eq!(format_offset(75, true), "+१:१५");
        assert_eq!(format_offset(0, false), "");
    }

    #[test]
    fn mark_labels_use_row_number_or_plus_count() {
        assert_eq!(mark_label(&[0], false), "1");
        assert_eq!(mark_label(&[9], false), "10");
        assert_eq!(mark_label(&[2, 3, 4], false), "+3");
        assert_eq!(mark_label(&[0], true), "१");
        assert_eq!(mark_label(&[9], true), "१०");
        assert_eq!(mark_label(&[2, 3, 4], true), "+३");
    }

    #[test]
    fn world_model_carries_marks_from_city_angles() {
        let cities = [
            city("Kathmandu", "Asia/Kathmandu"),
            city("New York", "America/New_York"),
        ];
        let model = build("2026-01-15T12:00:00Z", "UTC", &cities, 0).unwrap();
        assert_eq!(model.marks.len(), 2);
        assert_eq!(model.marks[0].cities, vec![0]);
        assert_eq!(model.marks[1].cities, vec![1]);
    }
}
