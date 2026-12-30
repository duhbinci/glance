//! When the dark-room clock covers the dashboard, from the phone's light sensor.

/// Darker than this, in lux, counts as a dark room.
const DARK_LUX: f32 = 3.0;
/// Brighter than this counts as light again. Between the two nothing changes.
const LIGHT_LUX: f32 = 15.0;
/// The room must stay dark, and the phone untouched, for this long.
const DARK_FOR_MS: f64 = 30_000.0;
/// The clock moves a little this often, so it does not burn into the screen.
const SHIFT_EVERY_MS: f64 = 120_000.0;
/// Places of the clock, in hundredths of the shorter screen side.
const SHIFTS: [(f32, f32); 8] = [
    (0.0, 0.0),
    (3.0, -2.0),
    (-3.0, 2.0),
    (2.0, 3.0),
    (-4.0, -1.0),
    (4.0, 1.0),
    (-2.0, -3.0),
    (1.0, 2.0),
];

/// Follows the light and decides when the night clock shows.
#[derive(Clone, Debug, Default)]
pub struct Night {
    dark_since: Option<f64>,
    on_since: Option<f64>,
}

impl Night {
    /// True while the night clock shows.
    pub fn is_on(&self) -> bool {
        self.on_since.is_some()
    }

    /// Takes the latest light reading. `lux` is `None` without a sensor or while the clock is
    /// turned off; `busy` is true while the phone is in use. Returns true when the clock came or went.
    pub fn tick(&mut self, now_ms: f64, lux: Option<f32>, busy: bool) -> bool {
        let was_on = self.is_on();
        match lux {
            None => *self = Self::default(),
            Some(lux) if lux > LIGHT_LUX => *self = Self::default(),
            Some(lux) if lux < DARK_LUX && self.dark_since.is_none() => {
                self.dark_since = Some(now_ms);
            }
            Some(_) => {}
        }
        if !was_on {
            if busy && self.dark_since.is_some() {
                self.dark_since = Some(now_ms);
            } else if self
                .dark_since
                .is_some_and(|since| now_ms - since >= DARK_FOR_MS)
            {
                self.on_since = Some(now_ms);
            }
        }
        was_on != self.is_on()
    }

    /// A touch brings the dashboard back; the room has to be dark for a while again.
    pub fn wake(&mut self, now_ms: f64) {
        self.on_since = None;
        if self.dark_since.is_some() {
            self.dark_since = Some(now_ms);
        }
    }

    /// Where the clock stands now, in hundredths of the shorter screen side.
    pub fn shift(&self, now_ms: f64) -> (f32, f32) {
        let on_for = self.on_since.map_or(0.0, |since| (now_ms - since).max(0.0));
        let step = (on_for / SHIFT_EVERY_MS) as usize;
        SHIFTS[step % SHIFTS.len()]
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_dark_room_brings_the_clock_after_half_a_minute() {
        let mut night = Night::default();
        assert!(!night.tick(0.0, Some(0.0), false));
        assert!(!night.tick(29_000.0, Some(0.0), false));
        assert!(night.tick(30_000.0, Some(0.0), false));
        assert!(night.is_on());
        // A little light changes nothing, a lamp does.
        assert!(!night.tick(31_000.0, Some(10.0), false));
        assert!(night.is_on());
        assert!(night.tick(32_000.0, Some(16.0), false));
        assert!(!night.is_on());
    }

    #[test]
    fn use_postpones_it_and_a_touch_wakes_it() {
        let mut night = Night::default();
        night.tick(0.0, Some(1.0), false);
        assert!(!night.tick(30_000.0, Some(1.0), true));
        assert!(!night.tick(59_000.0, Some(1.0), false));
        assert!(night.tick(60_000.0, Some(1.0), false));
        night.wake(70_000.0);
        assert!(!night.is_on());
        assert!(!night.tick(99_000.0, Some(1.0), false));
        assert!(night.tick(100_000.0, Some(1.0), false));
    }

    #[test]
    fn without_a_reading_it_never_shows() {
        let mut night = Night::default();
        night.tick(0.0, Some(0.0), false);
        assert!(night.tick(30_000.0, Some(0.0), false));
        assert!(night.tick(31_000.0, None, false));
        assert!(!night.tick(90_000.0, None, false));
    }

    #[test]
    fn the_clock_wanders() {
        let mut night = Night::default();
        night.tick(0.0, Some(0.0), false);
        night.tick(30_000.0, Some(0.0), false);
        assert_eq!(night.shift(30_000.0), SHIFTS[0]);
        assert_eq!(night.shift(150_000.0), SHIFTS[1]);
        assert_eq!(night.shift(30_000.0 + 8.0 * 120_000.0), SHIFTS[0]);
    }
}
