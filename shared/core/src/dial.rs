//! Dial drag maths.

use std::f64::consts::PI;

/// Minutes in one full turn of the 24-hour dial.
const MINUTES_PER_TURN: f64 = 1440.0;

/// Returns the signed change in minutes for a drag from `from` to `to` around `centre`.
///
/// Coordinates are in screen space (x to the right, y down), so clockwise is positive.
/// The result is the shortest arc and lies in `[-720, 720)`.
pub fn drag_minutes(from: (f64, f64), to: (f64, f64), centre: (f64, f64)) -> f64 {
    let start_angle = (from.1 - centre.1).atan2(from.0 - centre.0);
    let end_angle = (to.1 - centre.1).atan2(to.0 - centre.0);
    let delta = (end_angle - start_angle + PI).rem_euclid(2.0 * PI) - PI;
    delta * MINUTES_PER_TURN / (2.0 * PI)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn assert_close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn quarter_turns_are_six_hours() {
        let centre = (0.0, 0.0);
        // Clockwise: top to right to bottom to left.
        assert_close(drag_minutes((0.0, -1.0), (1.0, 0.0), centre), 360.0);
        assert_close(drag_minutes((1.0, 0.0), (0.0, 1.0), centre), 360.0);
        assert_close(drag_minutes((0.0, 1.0), (-1.0, 0.0), centre), 360.0);
        assert_close(drag_minutes((-1.0, 0.0), (0.0, -1.0), centre), 360.0);
        // Opposite points give the negative of half a turn.
        assert_close(drag_minutes((0.2, -1.0), (-0.2, 1.0), centre), -720.0);
    }

    #[test]
    fn across_wrap_around_point_clockwise() {
        // Screen angle 170 degrees to 190 degrees (-170), crossing atan2's wrap.
        let from = (170_f64.to_radians().cos(), 170_f64.to_radians().sin());
        let to = ((-170_f64).to_radians().cos(), (-170_f64).to_radians().sin());
        assert_close(drag_minutes(from, to, (0.0, 0.0)), 80.0);
    }

    #[test]
    fn across_wrap_around_point_anticlockwise() {
        let from = ((-170_f64).to_radians().cos(), (-170_f64).to_radians().sin());
        let to = (170_f64.to_radians().cos(), 170_f64.to_radians().sin());
        assert_close(drag_minutes(from, to, (0.0, 0.0)), -80.0);
    }

    #[test]
    fn drag_uses_centre_offset() {
        let centre = (100.0, 50.0);
        let from = (centre.0, centre.1 - 10.0);
        let to = (centre.0 + 10.0, centre.1);
        assert_close(drag_minutes(from, to, centre), 360.0);
    }
}
