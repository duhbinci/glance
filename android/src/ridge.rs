//! Crest line of the Music page's mountain range.
//!
//! It starts as the Annapurna range seen from Pokhara, and the song shapes the mountains: by its
//! loudness where that is known from an earlier play, and by a guess of its own (quiet and loud
//! sections drawn from its name) where it was not heard yet. Each song gets one range when it
//! starts and keeps it to the end, so only the progress moves. One song's range morphs into the
//! next.

use std::cell::RefCell;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};

use crate::ui::{GlanceApp, RidgeShape};

/// Parts a song is divided into. The crest has one more point than this.
pub const BINS: usize = 120;

/// Annapurna South, Annapurna I, Machhapuchhre, Annapurna III, IV and II, then Lamjung Himal,
/// computed from elevation data by `scripts/annapurna_skyline.py`.
const ANNAPURNA: [f32; BINS + 1] = [
    0.422, 0.42, 0.43, 0.438, 0.487, 0.52, 0.546, 0.572, 0.57, 0.576, 0.592, 0.634, 0.691, 0.791,
    0.842, 0.849, 0.835, 0.821, 0.812, 0.807, 0.807, 0.771, 0.715, 0.763, 0.766, 0.751, 0.764,
    0.752, 0.711, 0.676, 0.662, 0.668, 0.673, 0.66, 0.654, 0.638, 0.616, 0.627, 0.643, 0.649,
    0.707, 0.742, 0.767, 0.764, 0.779, 0.782, 0.873, 0.943, 1.0, 0.988, 0.903, 0.832, 0.786, 0.763,
    0.741, 0.713, 0.694, 0.701, 0.761, 0.778, 0.755, 0.758, 0.74, 0.723, 0.7, 0.642, 0.526, 0.533,
    0.528, 0.504, 0.449, 0.47, 0.493, 0.518, 0.541, 0.62, 0.646, 0.658, 0.731, 0.767, 0.791, 0.87,
    0.903, 0.867, 0.859, 0.848, 0.841, 0.833, 0.841, 0.877, 0.931, 0.934, 0.898, 0.881, 0.811,
    0.785, 0.771, 0.743, 0.695, 0.708, 0.742, 0.739, 0.75, 0.731, 0.753, 0.776, 0.81, 0.813, 0.803,
    0.787, 0.794, 0.757, 0.691, 0.653, 0.576, 0.485, 0.515, 0.537, 0.533, 0.523, 0.497,
];

/// Lowest crest, so quiet parts are still a ridge.
const FLOOR: f32 = 0.42;

/// How much a guessed part shapes the range; the rest stays Annapurna.
const GUESS_SHARE: f32 = 0.6;
/// Points over which a heard part runs into a guessed one.
const JOIN: usize = 4;
/// How long one range takes to become the next.
const MORPH: Duration = Duration::from_millis(900);
const MORPH_STEP: Duration = Duration::from_millis(33);
/// The loudness of an earlier play may arrive this long after the song itself.
const SETTLE: Duration = Duration::from_secs(3);
/// Known parts that make loudness an earlier play, not the start of this one.
const PLAYED_BEFORE: usize = BINS / 2;

/// Loudness (0..1) guessed for each point of a song nobody has heard here yet: a soft start and
/// end, and quiet and loud sections in between. The same song always gets the same guess.
fn guess(title: &str, artist: &str) -> Vec<f32> {
    let mut state = title
        .bytes()
        .chain([0])
        .chain(artist.bytes())
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        })
        | 1;
    let mut random = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 48) as f32 / 65_535.0
    };
    let mut points: Vec<f32> = Vec::with_capacity(BINS + 1);
    let mut loud = random() > 0.6;
    while points.len() <= BINS {
        let length = 7 + (random() * 12.0) as usize;
        let height = if loud { 0.72 } else { 0.18 } + random() * 0.24;
        for _ in 0..length {
            points.push(height + (random() - 0.5) * 0.22);
        }
        loud = !loud;
    }
    points.truncate(BINS + 1);
    // Sections run into each other.
    let smooth = |index: usize| {
        let near = &points[index.saturating_sub(1)..(index + 2).min(points.len())];
        near.iter().sum::<f32>() / near.len() as f32
    };
    (0..points.len())
        .map(|index| {
            let start = (index as f32 / 6.0).min(1.0);
            let end = ((BINS - index) as f32 / 9.0).min(1.0);
            (smooth(index) * start.min(end)).clamp(0.0, 1.0)
        })
        .collect()
}

fn blend(base: f32, share: f32, song: f32) -> f32 {
    (1.0 - share) * base + share * (FLOOR + (1.0 - FLOOR) * song)
}

/// Crest heights (0..1) of a song with loudness `bins` of 0..=100, `None` where it was not heard.
pub fn crest(title: &str, artist: &str, bins: &[Option<u8>]) -> Vec<f32> {
    let guessed: Vec<f32> = ANNAPURNA
        .iter()
        .zip(guess(title, artist))
        .map(|(base, song)| blend(*base, GUESS_SHARE, song))
        .collect();
    let mut known: Vec<f32> = bins
        .iter()
        .flatten()
        .map(|level| f32::from(*level))
        .collect();
    if bins.len() != BINS || known.is_empty() {
        return guessed;
    }
    known.sort_by(f32::total_cmp);
    let at = |part: f32| known[((known.len() - 1) as f32 * part) as usize];
    // Stretch the song's own range. The more even the song, the more of Annapurna stays.
    let middle = at(0.5);
    let spread = at(0.95) - at(0.05);
    let low = at(0.05).min(middle - 3.0);
    let high = at(0.95).max(middle + 3.0);
    let share = (spread / 10.0).clamp(0.3, 0.8);
    let level = |index: usize| {
        let level = f32::from((*bins.get(index)?)?);
        Some(((level - low) / (high - low)).clamp(0.0, 1.0))
    };
    let heard: Vec<Option<f32>> = ANNAPURNA
        .iter()
        .enumerate()
        .map(|(point, base)| {
            let sides = [point.checked_sub(1).and_then(level), level(point)];
            let count = sides.iter().flatten().count();
            let song = sides.iter().flatten().sum::<f32>() / count as f32;
            (count > 0).then(|| blend(*base, share, song))
        })
        .collect();
    // As rounded as the guessed parts, so the two look like one range.
    let heard: Vec<Option<f32>> = (0..heard.len())
        .map(|point| {
            let own = heard[point]?;
            let side = |at: Option<usize>| at.and_then(|at| *heard.get(at)?).unwrap_or(own);
            Some(own * 0.5 + (side(point.checked_sub(1)) + side(Some(point + 1))) * 0.25)
        })
        .collect();
    guessed
        .iter()
        .enumerate()
        .map(|(point, guess)| {
            if let Some(height) = heard[point] {
                return height;
            }
            // Next to a heard part, start from its height so there is no step.
            let near = (1..JOIN).find_map(|distance| {
                let before = point.checked_sub(distance).and_then(|at| heard[at]);
                let height = before.or_else(|| *heard.get(point + distance)?)?;
                Some((height, distance as f32 / JOIN as f32))
            });
            near.map_or(*guess, |(height, far)| height + (guess - height) * far)
        })
        .collect()
}

/// Closed SVG path of a crest in a `width` x `height` box.
fn path(width: f32, height: f32, crest: &ModelRc<f32>) -> String {
    let steps = crest.row_count().saturating_sub(1).max(1) as f32;
    let mut path = String::with_capacity(crest.row_count() * 16);
    for (index, value) in crest.iter().enumerate() {
        let command = if index == 0 { 'M' } else { 'L' };
        let (x, y) = (width * index as f32 / steps, height * (1.0 - value));
        let _ = write!(path, "{command}{x:.1} {y:.1} ");
    }
    if !path.is_empty() {
        let _ = write!(path, "L{width:.1} {height:.1} L0 {height:.1} Z");
    }
    path
}

/// The one range a song keeps while it plays.
struct Range {
    title: String,
    artist: String,
    crest: Vec<f32>,
    /// Shaped by an earlier play, or too late for one to change it.
    fixed: bool,
    since: Instant,
}

impl Range {
    fn new(title: &str, artist: &str, bins: &[Option<u8>], now: Instant) -> Self {
        let fixed = played_before(bins);
        Self {
            title: title.to_owned(),
            artist: artist.to_owned(),
            crest: crest(title, artist, if fixed { bins } else { &[] }),
            fixed,
            since: now,
        }
    }

    fn is_for(&self, title: &str, artist: &str) -> bool {
        self.title == title && self.artist == artist
    }

    /// Takes the loudness of an earlier play if it comes right after the song started.
    fn settle(&mut self, bins: &[Option<u8>], now: Instant) {
        if self.fixed {
            return;
        }
        if now.duration_since(self.since) > SETTLE {
            self.fixed = true;
        } else if played_before(bins) {
            self.crest = crest(&self.title, &self.artist, bins);
            self.fixed = true;
        }
    }
}

fn played_before(bins: &[Option<u8>]) -> bool {
    bins.iter().flatten().count() >= PLAYED_BEFORE
}

/// The change from one range to the next.
#[derive(Default)]
struct Morph {
    /// Range of the last song shown; it survives a short loss of the helper.
    range: Option<Range>,
    timer: Timer,
    target: Vec<f32>,
    /// A song's range is on screen, so the next one has something to come from.
    song: bool,
}

thread_local! {
    static STATE: RefCell<Morph> = RefCell::default();
}

fn set(ui: &GlanceApp, crest: Vec<f32>) {
    ui.set_music_crest(ModelRc::new(VecModel::from(crest)));
}

/// Shows the range of a song (title, artist, loudness); `None` shows Annapurna.
pub fn show(ui: &GlanceApp, song: Option<(&str, &str, &[Option<u8>])>) {
    STATE.with_borrow_mut(|state| {
        let target = song.map_or_else(
            || ANNAPURNA.to_vec(),
            |(title, artist, bins)| {
                let now = Instant::now();
                match &mut state.range {
                    Some(range) if range.is_for(title, artist) => {
                        range.settle(bins, now);
                        range.crest.clone()
                    }
                    range => range
                        .insert(Range::new(title, artist, bins, now))
                        .crest
                        .clone(),
                }
            },
        );
        let from: Vec<f32> = ui.get_music_crest().iter().collect();
        // Called every second: only a changed range is worth drawing again.
        let current = if state.timer.running() {
            &state.target
        } else {
            &from
        };
        if *current == target {
            state.song = song.is_some();
            return;
        }
        let animate = state.song && ui.get_music_on_screen() && from.len() == target.len();
        state.song = song.is_some();
        state.target.clone_from(&target);
        if !animate {
            state.timer.stop();
            set(ui, target);
            return;
        }
        let weak = ui.as_weak();
        let start = Instant::now();
        state.timer.start(TimerMode::Repeated, MORPH_STEP, move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let part = (start.elapsed().as_secs_f32() / MORPH.as_secs_f32()).min(1.0);
            if part >= 1.0 {
                set(&ui, target.clone());
                STATE.with_borrow(|state| state.timer.stop());
                return;
            }
            // Slow, fast, slow.
            let eased = part * part * (3.0 - 2.0 * part);
            let between = from.iter().zip(&target);
            set(
                &ui,
                between
                    .map(|(from, to)| from + (to - from) * eased)
                    .collect(),
            );
        });
    });
}

/// Connects the path builder and shows the plain range.
pub fn attach(ui: &GlanceApp) {
    ui.global::<RidgeShape>()
        .on_path(|width, height, crest| SharedString::from(path(width, height, &crest)));
    show(ui, None);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn every_song_has_its_own_range_before_it_is_heard() {
        let one = crest("One", "A", &[]);
        assert_eq!(one, crest("One", "A", &[None; BINS]));
        assert_ne!(one, crest("Two", "A", &[]));
        assert_ne!(one, crest("One", "B", &[]));
        assert_ne!(one, ANNAPURNA);
        assert_eq!(one.len(), BINS + 1);
        assert!(one.iter().all(|height| (0.3..=1.0).contains(height)));
    }

    #[test]
    fn a_gap_at_either_end_joins_the_heard_part_without_a_step() {
        let mut bins: Vec<Option<u8>> = (0..BINS)
            .map(|bin| Some(60 + (bin * 7 % 30) as u8))
            .collect();
        bins[..12].fill(None);
        bins[104..].fill(None);
        let shaped = crest("One", "A", &bins);
        let unheard = crest("One", "A", &[]);
        assert_eq!(shaped[..8], unheard[..8]);
        assert_eq!(shaped[109..], unheard[109..]);
        // The points next to the heard part lie between its height and the guess.
        for (point, edge) in [(11, 12), (105, 104)] {
            let (low, high) = (
                shaped[edge].min(unheard[point]),
                shaped[edge].max(unheard[point]),
            );
            assert!((low..=high).contains(&shaped[point]), "point {point}");
        }
    }

    #[test]
    fn a_song_keeps_its_range_while_it_is_heard() {
        let start = Instant::now();
        let mut range = Range::new("One", "A", &[], start);
        let first = range.crest.clone();
        let mut bins = vec![None; BINS];
        for second in 0..BINS {
            bins[second] = Some((second * 37 % 90) as u8);
            range.settle(&bins, start + Duration::from_secs(second as u64));
            assert_eq!(range.crest, first, "second {second}");
        }
    }

    #[test]
    fn an_earlier_play_shapes_the_range_only_at_the_start() {
        let start = Instant::now();
        let bins: Vec<Option<u8>> = (0..BINS).map(|bin| Some((bin * 7 % 90) as u8)).collect();
        let shaped = crest("One", "A", &bins);
        assert_eq!(Range::new("One", "A", &bins, start).crest, shaped);

        let mut soon = Range::new("One", "A", &[], start);
        soon.settle(&bins, start + Duration::from_secs(1));
        assert_eq!(soon.crest, shaped);

        let mut late = Range::new("One", "A", &[], start);
        late.settle(&bins, start + SETTLE + Duration::from_secs(1));
        assert_eq!(late.crest, crest("One", "A", &[]));
    }

    #[test]
    fn a_new_song_morphs_only_while_the_page_is_visible() {
        let ui = crate::test_platform::test_ui();
        let shown = |ui: &GlanceApp| ui.get_music_crest().iter().collect::<Vec<f32>>();
        show(&ui, Some(("One", "A", &[])));
        assert_eq!(shown(&ui), crest("One", "A", &[]));
        show(&ui, Some(("Two", "A", &[])));
        assert_eq!(shown(&ui), crest("Two", "A", &[]), "Home is on screen");

        ui.set_page_dragging(true);
        ui.set_page_position(5.0);
        show(&ui, Some(("Three", "A", &[])));
        assert_eq!(shown(&ui), crest("Two", "A", &[]), "still on its way");
        std::thread::sleep(MORPH + MORPH_STEP);
        slint::platform::update_timers_and_animations();
        slint::platform::update_timers_and_animations();
        assert_eq!(shown(&ui), crest("Three", "A", &[]));
    }

    #[test]
    fn loud_parts_are_higher_and_heights_stay_in_range() {
        let bins: Vec<Option<u8>> = (0..BINS)
            .map(|bin| Some(if bin < 60 { 20 } else { 90 }))
            .collect();
        let shaped = crest("One", "A", &bins);
        assert!(shaped[100] > shaped[20] + 0.3);
        assert!(shaped.iter().all(|height| (0.3..=1.0).contains(height)));
    }

    #[test]
    fn an_even_song_keeps_the_shape_of_annapurna() {
        let bins: Vec<Option<u8>> = (0..BINS).map(|bin| Some(84 + (bin % 2) as u8)).collect();
        let shaped = crest("One", "A", &bins);
        // Machhapuchhre still stands well above the gap east of Annapurna III.
        assert!(shaped[48] > shaped[70] + 0.25);
    }

    #[test]
    fn path_is_closed_and_spans_the_box() {
        let model = ModelRc::new(VecModel::from(vec![0.0, 1.0, 0.5]));
        assert_eq!(
            path(100.0, 10.0, &model),
            "M0.0 10.0 L50.0 0.0 L100.0 5.0 L100.0 10.0 L0 10.0 Z"
        );
        assert_eq!(path(100.0, 10.0, &ModelRc::default()), "");
    }
}
