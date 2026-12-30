//! The Library page and the Home feed: downloads, what comes next and what just arrived.

use glance_core::Timestamp;
use slint::{ModelRc, SharedString, VecModel};

use crate::server_model::{DownloadViewRow, MediaItemRow, ServerView, format_rate};
use crate::ui::{GlanceApp, HomeFeedRow, LibraryDay, LibraryEvent, LibraryRow, ServerDownloadRow};

const DAY_MS: i64 = 86_400_000;
/// Downloads, arrivals and later releases the page has room for.
const SHOWN: usize = 3;
/// Releases that fit into one day of the calendar.
const DAY_EVENTS: usize = 2;
const WEEK_DAYS: i32 = 7;
/// Entries of the Home strip, and how many of them may lie ahead when something arrived.
const FEED_ROWS: usize = 4;
const FEED_AHEAD: usize = 3;
/// Up to this long before it starts, an entry shows the time left.
const SOON_MS: i64 = 12 * 3_600_000;

/// Values of the Library page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LibraryView {
    summary: String,
    downloads: Vec<Download>,
    /// Today and the six days after it.
    days: Vec<Day>,
    later: Vec<Row>,
    recent: Vec<Row>,
    calendar_empty: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Day {
    name: String,
    number: String,
    events: Vec<Event>,
    more: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Event {
    title: String,
    sub: String,
    time: String,
    kind: &'static str,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Download {
    name: String,
    detail: String,
    progress: f32,
    bad: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Row {
    title: String,
    moment: String,
    kind: &'static str,
}

/// One line of the Home feed before it is worded.
#[derive(Clone, Debug, PartialEq)]
pub struct FeedItem {
    /// When it starts, airs, ended or arrived.
    pub at: Timestamp,
    /// Event, show or movie title.
    pub title: String,
    /// Episode, year or the calendar's name.
    pub detail: String,
    /// True for a date without a time of day, such as a movie release.
    pub whole_day: bool,
    /// True while a meeting is running.
    pub live: bool,
    /// True for a show or movie, false for a meeting.
    pub media: bool,
}

/// One entry of the Home strip, worded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FeedRow {
    moment: String,
    title: String,
    detail: String,
    soon: bool,
}

/// Movies have a release date, which Radarr gives as midnight UTC.
fn is_movie(item: &MediaItemRow) -> bool {
    item.kind == "movie"
}

fn is_error(item: &MediaItemRow) -> bool {
    item.kind == "err"
}

/// Decides the colour of an entry.
fn kind(item: &MediaItemRow) -> &'static str {
    if is_movie(item) {
        "movie"
    } else if item.anime {
        "anime"
    } else {
        "tv"
    }
}

/// The day ("Today", "Tomorrow", "Fri", "14 Jan"), the time of day and the days until `at`.
/// `whole_day` reads the date in UTC, as release dates come.
fn day_and_time(
    at: Timestamp,
    now: Timestamp,
    zone: &str,
    whole_day: bool,
) -> (String, String, i32) {
    let zone = jiff::tz::TimeZone::get(zone).unwrap_or(jiff::tz::TimeZone::UTC);
    let today = now.to_zoned_datetime(zone.clone()).date();
    let local = at.to_zoned_datetime(if whole_day {
        jiff::tz::TimeZone::UTC
    } else {
        zone
    });
    let days = today
        .until(local.date())
        .map_or(i32::MAX, |span| span.get_days());
    let day = match days {
        0 if !whole_day && local.hour() >= 18 => "Tonight".to_owned(),
        0 => "Today".to_owned(),
        1 => "Tomorrow".to_owned(),
        2..=6 => local.strftime("%a").to_string(),
        // The year only when the day alone could be misread.
        -300..=300 => local.strftime("%-d %b").to_string(),
        _ => local.strftime("%-d %b %Y").to_string(),
    };
    (day, local.strftime("%-I:%M %p").to_string(), days)
}

/// "Tonight 8:45 PM", "Tomorrow", "Fri 8:45 PM" or "14 Jan"; `whole_day` leaves out the time.
fn moment_text(at: Timestamp, now: Timestamp, zone: &str, whole_day: bool) -> String {
    let (day, time, days) = day_and_time(at, now, zone, whole_day);
    if whole_day || !(0..=6).contains(&days) {
        day
    } else {
        format!("{day} {time}")
    }
}

/// "1 h 47 min" until `at`; at least a minute.
fn time_left(at: Timestamp, now: Timestamp) -> String {
    let ms = at.as_millisecond().saturating_sub(now.as_millisecond());
    span_text(u64::try_from(ms / 1000).unwrap_or(0))
}

/// "3 min", "2 h 10 min" or "4 days".
fn span_text(seconds: u64) -> String {
    let minutes = (seconds / 60).max(1);
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{minutes} min"),
        (hours, _) if hours >= 48 => format!("{} days", hours / 24),
        (hours, 0) => format!("{hours} h"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

fn joined(parts: &[&str]) -> String {
    let parts: Vec<&str> = parts
        .iter()
        .copied()
        .filter(|part| !part.is_empty())
        .collect();
    parts.join(" \u{b7} ")
}

/// Splits a release name such as `Frieren.S02E05.1080p.WEB.x265` into title and episode or year.
/// A name in no known form stays as it is.
fn release_name(name: &str) -> (String, String) {
    let spaced = name.replace(['.', '_'], " ");
    let mut text = spaced.trim();
    // A leading "[Group]".
    if let Some((_, rest)) = text.strip_prefix('[').and_then(|rest| rest.split_once(']'))
        && !rest.trim().is_empty()
    {
        text = rest.trim();
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    let bare = |word: &str| {
        word.trim_matches(|c: char| !c.is_ascii_alphanumeric())
            .to_ascii_uppercase()
    };
    let end = words.iter().enumerate().skip(1).find_map(|(place, word)| {
        let word = bare(word);
        let year = word.len() == 4
            && (word.starts_with("19") || word.starts_with("20"))
            && word.bytes().all(|b| b.is_ascii_digit());
        if year || is_episode(&word) {
            Some((place, word))
        } else if matches!(
            word.as_str(),
            "2160P" | "1080P" | "720P" | "480P" | "WEB" | "WEB-DL" | "BLURAY"
        ) {
            Some((place, String::new()))
        } else {
            None
        }
    });
    let Some((place, tag)) = end else {
        return (name.trim().to_owned(), String::new());
    };
    let title = words[..place].join(" ");
    let title = title.trim_end_matches([' ', '-', '(', '[']).to_owned();
    if title.is_empty() {
        (name.trim().to_owned(), String::new())
    } else {
        (title, tag)
    }
}

/// "S02", "S02E05" and "S02E05E06".
fn is_episode(word: &str) -> bool {
    word.strip_prefix('S').is_some_and(|rest| {
        rest.starts_with(|c: char| c.is_ascii_digit())
            && rest.len() >= 2
            && rest.chars().all(|c| c.is_ascii_digit() || c == 'E')
    })
}

/// What a download does when it is not simply loading, such as "Stalled".
fn state_text(row: &DownloadViewRow) -> String {
    let mut chars = row.state.chars();
    match chars.next() {
        Some(first) if row.bad || row.down_bps == 0 => first.to_uppercase().chain(chars).collect(),
        _ => String::new(),
    }
}

fn percent(row: &DownloadViewRow) -> String {
    // 100% only when it is complete.
    format!("{:.0}%", (row.progress.clamp(0.0, 1.0) * 100.0).floor())
}

fn download(row: &DownloadViewRow) -> Download {
    let (title, episode) = release_name(&row.name);
    let state = state_text(row);
    let left = row.eta_sec.map(span_text).unwrap_or_default();
    Download {
        name: if episode.is_empty() {
            title
        } else {
            format!("{title} {episode}")
        },
        detail: if state.is_empty() {
            joined(&[&percent(row), &left])
        } else {
            joined(&[&percent(row), &state])
        },
        progress: row.progress,
        bad: row.bad,
    }
}

/// "5 min ago", "3 h ago", "2 days ago".
fn ago_text(at: Timestamp, now: Timestamp) -> String {
    crate::work::when_text(at, now)
}

/// True while the entry is still ahead; a movie counts until its release day is over.
fn is_ahead(item: &MediaItemRow, now: Timestamp) -> bool {
    let grace = if is_movie(item) { DAY_MS } else { 0 };
    item.at
        .is_some_and(|at| at.as_millisecond() + grace > now.as_millisecond())
}

fn event(item: &MediaItemRow, time: String) -> Event {
    let mut parts = item.sub.split(" \u{b7} ");
    Event {
        title: item.title.clone(),
        // "S02E06" of "S02E06 · Title", and "Digital" of "2026 · Digital".
        sub: if is_movie(item) {
            parts.last()
        } else {
            parts.next()
        }
        .unwrap_or_default()
        .to_owned(),
        time: if is_movie(item) { String::new() } else { time },
        kind: kind(item),
    }
}

/// "Severance S3" for the first episode of a season, else the title.
fn later_title(item: &MediaItemRow) -> String {
    let season = item
        .sub
        .strip_prefix('S')
        .and_then(|rest| rest.split(|c: char| !c.is_ascii_digit()).next())
        .and_then(|digits| digits.parse::<u32>().ok());
    match season {
        Some(season) if item.premiere => format!("{} S{season}", item.title),
        _ => item.title.clone(),
    }
}

/// "3 downloads · 5.0 MB/s", "Nothing downloading", or why it is not known.
fn summary(server: &ServerView) -> String {
    let rows = &server.download_rows;
    let quiet = server.downloads_placeholder.is_empty()
        || server.downloads_placeholder == "No active downloads.";
    match rows.len() {
        0 if quiet => "Nothing downloading".to_owned(),
        0 => server.downloads_placeholder.clone(),
        count => {
            let speed = rows
                .iter()
                .fold(0u64, |sum, row| sum.saturating_add(row.down_bps));
            let speed = if speed > 0 {
                format_rate(Some(speed))
            } else {
                String::new()
            };
            let noun = if count == 1 { "download" } else { "downloads" };
            joined(&[&format!("{count} {noun}"), &speed])
        }
    }
}

impl LibraryView {
    /// Builds the page from the values of the helper that has the library.
    pub fn build(server: &ServerView, now: Timestamp, zone: &str) -> Self {
        let mut ahead: Vec<(Timestamp, &MediaItemRow)> = server
            .upcoming_items
            .iter()
            .filter(|item| !is_error(item) && is_ahead(item, now))
            .filter_map(|item| Some((item.at?, item)))
            .collect();
        ahead.sort_by_key(|(at, _)| *at);

        let time_zone = jiff::tz::TimeZone::get(zone).unwrap_or(jiff::tz::TimeZone::UTC);
        let mut date = now.to_zoned_datetime(time_zone).date();
        let mut days = Vec::new();
        for index in 0..WEEK_DAYS {
            days.push(Day {
                name: if index == 0 {
                    "Today".to_owned()
                } else {
                    date.strftime("%a").to_string()
                },
                number: date.day().to_string(),
                ..Day::default()
            });
            date = date.tomorrow().unwrap_or(date);
        }
        let mut later = Vec::new();
        for (at, item) in ahead {
            let (day_name, time, offset) = day_and_time(at, now, zone, is_movie(item));
            // West of Greenwich a movie's release day can end a little into the local next day.
            match usize::try_from(offset.max(0))
                .ok()
                .and_then(|index| days.get_mut(index))
            {
                Some(day) if day.events.len() < DAY_EVENTS => day.events.push(event(item, time)),
                Some(day) => day.more += 1,
                None => later.push((day_name, item)),
            }
        }
        // New seasons and movies are worth waiting for; weekly episodes only fill an empty strip.
        if later
            .iter()
            .any(|(_, item)| item.premiere || is_movie(item))
        {
            later.retain(|(_, item)| item.premiere || is_movie(item));
        }
        Self {
            summary: summary(server),
            downloads: server
                .download_rows
                .iter()
                .take(SHOWN)
                .map(download)
                .collect(),
            days,
            later: later
                .into_iter()
                .take(SHOWN)
                .map(|(moment, item)| Row {
                    title: later_title(item),
                    moment,
                    kind: kind(item),
                })
                .collect(),
            recent: server
                .activity_items
                .iter()
                .filter(|item| !is_error(item))
                .take(SHOWN)
                .map(|item| Row {
                    title: item.title.clone(),
                    moment: item.at.map(|at| ago_text(at, now)).unwrap_or_default(),
                    kind: kind(item),
                })
                .collect(),
            calendar_empty: server.upcoming_placeholder.clone(),
        }
    }

    /// Copies the page into Slint.
    pub fn apply(&self, ui: &GlanceApp) {
        ui.set_library_summary(self.summary.as_str().into());
        ui.set_library_downloads(ModelRc::new(VecModel::from(
            self.downloads
                .iter()
                .map(|row| ServerDownloadRow {
                    name: row.name.as_str().into(),
                    detail: row.detail.as_str().into(),
                    progress: row.progress,
                    bad: row.bad,
                })
                .collect::<Vec<_>>(),
        )));
        ui.set_library_days(ModelRc::new(VecModel::from(
            self.days
                .iter()
                .enumerate()
                .map(|(index, day)| LibraryDay {
                    name: day.name.as_str().into(),
                    number: day.number.as_str().into(),
                    today: index == 0,
                    events: ModelRc::new(VecModel::from(
                        day.events
                            .iter()
                            .map(|event| LibraryEvent {
                                title: event.title.as_str().into(),
                                sub: event.sub.as_str().into(),
                                time: event.time.as_str().into(),
                                kind: event.kind.into(),
                            })
                            .collect::<Vec<_>>(),
                    )),
                    more: i32::try_from(day.more).unwrap_or(i32::MAX),
                })
                .collect::<Vec<_>>(),
        )));
        ui.set_library_later(rows_model(&self.later));
        ui.set_library_recent(rows_model(&self.recent));
        ui.set_library_calendar_empty(self.calendar_empty.as_str().into());
    }
}

fn rows_model(rows: &[Row]) -> ModelRc<LibraryRow> {
    ModelRc::new(VecModel::from(
        rows.iter()
            .map(|row| LibraryRow {
                title: row.title.as_str().into(),
                moment: row.moment.as_str().into(),
                kind: row.kind.into(),
            })
            .collect::<Vec<_>>(),
    ))
}

/// Shows and movies for the Home feed: what comes next and what arrived.
pub fn feed_items(server: &ServerView, now: Timestamp) -> (Vec<FeedItem>, Vec<FeedItem>) {
    let item = |item: &MediaItemRow, whole_day| {
        Some(FeedItem {
            at: item.at?,
            title: item.title.clone(),
            detail: item.sub.clone(),
            whole_day,
            live: false,
            media: true,
        })
    };
    let next = server
        .upcoming_items
        .iter()
        .filter(|entry| !is_error(entry) && is_ahead(entry, now))
        .filter_map(|entry| item(entry, is_movie(entry)))
        .collect();
    let recent = server
        .activity_items
        .iter()
        .filter(|entry| !is_error(entry))
        .filter_map(|entry| item(entry, false))
        .collect();
    (next, recent)
}

/// Words the Home strip: up to three entries ahead, the soonest first, then the latest past ones.
pub fn build_feed(
    mut next: Vec<FeedItem>,
    mut recent: Vec<FeedItem>,
    now: Timestamp,
    zone: &str,
) -> Vec<FeedRow> {
    next.sort_by_key(|item| (!item.live, item.at));
    // Something new to watch says more than a meeting that is over.
    recent.sort_by_key(|item| (!item.media, std::cmp::Reverse(item.at)));
    let ahead = if recent.is_empty() {
        FEED_ROWS
    } else {
        FEED_AHEAD
    };
    // Meetings must not crowd out the next show.
    if let Some(show) = next.iter().position(|item| item.media)
        && show >= ahead
    {
        let show = next.remove(show);
        next.insert(ahead - 1, show);
    }
    let next = next.into_iter().take(ahead).map(|item| {
        let left = item.at.as_millisecond() - now.as_millisecond();
        if item.live {
            FeedRow {
                moment: "Now".to_owned(),
                title: item.title,
                detail: item.detail,
                soon: true,
            }
        } else if !item.whole_day && left < SOON_MS {
            let (_, time, _) = day_and_time(item.at, now, zone, false);
            FeedRow {
                moment: format!("In {}", time_left(item.at, now)),
                title: item.title,
                detail: joined(&[&time, &item.detail]),
                soon: true,
            }
        } else {
            FeedRow {
                moment: moment_text(item.at, now, zone, item.whole_day),
                title: item.title,
                detail: item.detail,
                soon: false,
            }
        }
    });
    let recent = recent.into_iter().map(|item| FeedRow {
        moment: format!(
            "{} {}",
            if item.media { "Added" } else { "Ended" },
            ago_text(item.at, now)
        ),
        title: item.title,
        detail: item.detail,
        soon: false,
    });
    next.chain(recent).take(FEED_ROWS).collect()
}

/// Copies the Home strip into Slint.
pub fn apply_feed(ui: &GlanceApp, feed: &[FeedRow]) {
    ui.set_home_feed(ModelRc::new(VecModel::from(
        feed.iter()
            .map(|row| HomeFeedRow {
                moment: SharedString::from(row.moment.as_str()),
                title: SharedString::from(row.title.as_str()),
                detail: SharedString::from(row.detail.as_str()),
                soon: row.soon,
            })
            .collect::<Vec<_>>(),
    )));
}

/// Sample values for design checks; `quiet` has nothing downloading.
pub fn preview(ui: &GlanceApp, now: Timestamp, quiet: bool) {
    let at =
        |hours: i64| Timestamp::from_millisecond(now.as_millisecond() + hours * 3_600_000).ok();
    let item = |title: &str, sub: &str, hours: i64, kind: &str, anime: bool, premiere: bool| {
        MediaItemRow {
            title: title.to_owned(),
            sub: sub.to_owned(),
            at: at(hours),
            kind: kind.to_owned(),
            source: String::new(),
            anime,
            premiere,
        }
    };
    let mut server = crate::server_model::placeholder_server_view();
    server.downloads_placeholder = String::new();
    server.upcoming_placeholder = String::new();
    if !quiet {
        server.download_rows = [
            ("Frieren.S02E05.1080p.WEB.x265", 0.62, 4_300_000, Some(185)),
            (
                "The.Long.Road.Home.2026.2160p.BluRay.REMUX",
                0.18,
                900_000,
                Some(7_800),
            ),
            ("Severance.S03E01.1080p", 0.03, 0, None),
        ]
        .into_iter()
        .map(|(name, progress, down_bps, eta_sec)| DownloadViewRow {
            name: name.to_owned(),
            detail: String::new(),
            progress,
            bad: false,
            state: if down_bps > 0 {
                "downloading"
            } else {
                "stalled"
            }
            .to_owned(),
            down_bps,
            eta_sec,
        })
        .collect();
    }
    server.upcoming_items = vec![
        item(
            "Frieren: Beyond Journey's End",
            "S02E06",
            5,
            "tv",
            true,
            false,
        ),
        item("One Piece", "S23E12 \u{b7} The Dawn", 30, "tv", true, false),
        item("The Rookie", "S09E01", 54, "tv", false, true),
        item("Slow Horses", "S06E04", 80, "tv", false, false),
        item(
            "Project Hail Mary",
            "2026 \u{b7} Digital",
            120,
            "movie",
            false,
            false,
        ),
        item("Severance", "S03E01", 24 * 20, "tv", false, true),
        item(
            "Dune: Part Three",
            "2026 \u{b7} In cinemas",
            24 * 40,
            "movie",
            false,
            false,
        ),
        item("Jujutsu Kaisen", "S04E01", 24 * 66, "tv", true, true),
        item(
            "Spider-Man: Beyond the Spider-Verse",
            "2027 \u{b7} In cinemas",
            24 * 170,
            "movie",
            false,
            false,
        ),
    ];
    server.activity_items = vec![
        item(
            "Frieren: Beyond Journey's End",
            "S02E05",
            -2,
            "tv",
            true,
            false,
        ),
        item("Sinners", "2025", -26, "movie", false, false),
        item("Pluribus", "S01E09", -50, "tv", false, false),
    ];
    let zone = crate::sample::HOME_ZONE;
    LibraryView::build(&server, now, zone).apply(ui);
    let (mut next, recent) = feed_items(&server, now);
    next.extend(at(1).map(|at| FeedItem {
        at,
        title: "Design review".to_owned(),
        detail: "Work".to_owned(),
        whole_day: false,
        live: false,
        media: false,
    }));
    apply_feed(ui, &build_feed(next, recent, now, zone));
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const NOW: &str = "2026-12-30T12:00:00Z";

    fn t(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn media(title: &str, at: &str, kind: &str) -> MediaItemRow {
        MediaItemRow {
            title: title.to_owned(),
            sub: String::new(),
            at: Some(t(at)),
            kind: kind.to_owned(),
            source: String::new(),
            anime: false,
            premiere: false,
        }
    }

    #[test]
    fn moments_name_the_day_and_movies_have_no_time() {
        let text = |at, whole| moment_text(t(at), t(NOW), "Asia/Kathmandu", whole);
        assert_eq!(text("2026-12-30T15:00:00Z", false), "Tonight 8:45 PM");
        // Past midnight in Kathmandu.
        assert_eq!(text("2026-12-30T19:00:00Z", false), "Tomorrow 12:45 AM");
        assert_eq!(text("2027-01-02T15:00:00Z", false), "Sat 8:45 PM");
        assert_eq!(text("2027-01-02T00:00:00Z", true), "Sat");
        assert_eq!(text("2027-02-14T00:00:00Z", true), "14 Feb");
        assert_eq!(text("2027-12-14T00:00:00Z", true), "14 Dec 2027");
        let new_york = moment_text(t("2027-01-01T00:00:00Z"), t(NOW), "America/New_York", true);
        assert_eq!(
            new_york, "Fri",
            "a release date does not shift with the zone"
        );
    }

    #[test]
    fn the_week_calendar_groups_by_day_and_drops_what_is_over() {
        let mut server = crate::server_model::placeholder_server_view();
        let mut anime = media("Anime", "2026-12-31T10:00:00Z", "tv");
        anime.anime = true;
        anime.sub = "S01E02 \u{b7} Title".to_owned();
        let mut season = media("Season", "2027-02-01T10:00:00Z", "tv");
        season.premiere = true;
        season.sub = "S03E01".to_owned();
        let mut film = media("Out today", "2026-12-30T00:00:00Z", "movie");
        film.sub = "2026 \u{b7} Digital".to_owned();
        server.upcoming_items = vec![
            media("Aired", "2026-12-30T11:00:00Z", "tv"),
            film,
            media("Sonarr", "2026-12-31T11:00:00Z", "err"),
            media("Third", "2026-12-31T12:00:00Z", "tv"),
            media("Second", "2026-12-31T11:00:00Z", "tv"),
            anime,
            media("Weekly", "2027-01-06T10:00:00Z", "tv"),
            season,
        ];
        let view = LibraryView::build(&server, t(NOW), "UTC");
        let heads: Vec<_> = view
            .days
            .iter()
            .map(|day| format!("{} {}", day.name, day.number))
            .collect();
        assert_eq!(
            heads,
            [
                "Today 30", "Thu 31", "Fri 1", "Sat 2", "Sun 3", "Mon 4", "Tue 5"
            ]
        );
        let event = |title: &str, sub: &str, time: &str, kind| Event {
            title: title.to_owned(),
            sub: sub.to_owned(),
            time: time.to_owned(),
            kind,
        };
        assert_eq!(
            view.days[0].events,
            [event("Out today", "Digital", "", "movie")]
        );
        assert_eq!(
            view.days[1].events,
            [
                event("Anime", "S01E02", "10:00 AM", "anime"),
                event("Second", "", "11:00 AM", "tv")
            ]
        );
        assert_eq!(view.days[1].more, 1);
        // The weekly episode makes room for the new season.
        assert_eq!(
            view.later,
            [Row {
                title: "Season S3".to_owned(),
                moment: "1 Feb".to_owned(),
                kind: "tv"
            }]
        );
        // A day belongs to the zone: 10 AM UTC is already the evening in Tokyo.
        let view = LibraryView::build(&server, t("2026-12-30T16:00:00Z"), "Asia/Tokyo");
        assert_eq!(view.days[0].number, "31");
        assert_eq!(view.days[0].events[1].time, "7:00 PM");
    }

    #[test]
    fn the_home_strip_mixes_meetings_and_shows_by_time() {
        let mut server = crate::server_model::placeholder_server_view();
        let mut show = media("Show", "2026-12-30T14:05:00Z", "tv");
        show.sub = "S01E02".to_owned();
        server.upcoming_items = vec![
            media("Much later", "2027-01-03T14:00:00Z", "tv"),
            show,
            media("Later", "2026-12-31T14:00:00Z", "tv"),
        ];
        server.activity_items = vec![media("Arrived", "2026-12-30T10:00:00Z", "tv")];
        let (mut next, mut recent) = feed_items(&server, t(NOW));
        let meeting = |title: &str, at: &str, live| FeedItem {
            at: t(at),
            title: title.to_owned(),
            detail: "Work".to_owned(),
            whole_day: false,
            live,
            media: false,
        };
        next.push(meeting("Meeting", "2026-12-30T11:30:00Z", true));
        recent.push(meeting("Standup", "2026-12-30T09:00:00Z", false));
        let row = |moment: &str, title: &str, detail: &str, soon| FeedRow {
            moment: moment.to_owned(),
            title: title.to_owned(),
            detail: detail.to_owned(),
            soon,
        };
        assert_eq!(
            build_feed(next.clone(), recent.clone(), t(NOW), "UTC"),
            [
                row("Now", "Meeting", "Work", true),
                row("In 2 h 5 min", "Show", "2:05 PM \u{b7} S01E02", true),
                row("Tomorrow 2:00 PM", "Later", "", false),
                row("Added 2 h ago", "Arrived", "", false),
            ]
        );
        let titles = |rows: Vec<FeedRow>| rows.into_iter().map(|row| row.title).collect::<Vec<_>>();
        assert_eq!(
            titles(build_feed(Vec::new(), recent, t(NOW), "UTC")),
            ["Arrived", "Standup"]
        );
        assert_eq!(build_feed(next.clone(), Vec::new(), t(NOW), "UTC").len(), 4);
        // Three more meetings come first, and the next show still has a place.
        for hour in ["12", "13", "13"] {
            next.push(meeting("Call", &format!("2026-12-30T{hour}:30:00Z"), false));
        }
        let over = vec![meeting("Over", "2026-12-30T11:00:00Z", false)];
        assert_eq!(
            titles(build_feed(next, over, t(NOW), "UTC")),
            ["Meeting", "Call", "Show", "Over"]
        );
    }

    #[test]
    fn release_names_become_titles() {
        let name = |text: &str| {
            let (title, tag) = release_name(text);
            format!("{title}|{tag}")
        };
        assert_eq!(name("Frieren.S02E05.1080p.WEB.x265"), "Frieren|S02E05");
        assert_eq!(
            name("[Group] One Piece - S23E12 [1080p]"),
            "One Piece|S23E12"
        );
        assert_eq!(name("The.Long.Road.(2026).2160p"), "The Long Road|2026");
        assert_eq!(name("Severance.S03.COMPLETE"), "Severance|S03");
        assert_eq!(name("Some_Show_720p"), "Some Show|");
        // Starts with a year, or has no known form.
        assert_eq!(name("1917.2019.1080p"), "1917|2019");
        assert_eq!(name("ubuntu-26.04.iso"), "ubuntu-26.04.iso|");
        assert_eq!(name("S02E05"), "S02E05|");
        assert_eq!(name(""), "|");
    }

    fn download_row(
        name: &str,
        progress: f32,
        down_bps: u64,
        eta_sec: Option<u64>,
    ) -> DownloadViewRow {
        DownloadViewRow {
            name: name.to_owned(),
            detail: String::new(),
            progress,
            bad: false,
            state: if down_bps > 0 {
                "downloading"
            } else {
                "stalled"
            }
            .to_owned(),
            down_bps,
            eta_sec,
        }
    }

    #[test]
    fn downloads_are_summed_up_and_the_first_three_shown() {
        let mut server = crate::server_model::placeholder_server_view();
        let view = LibraryView::build(&server, t(NOW), "UTC");
        assert_eq!(view.summary, "Pair a helper to see downloads");
        server.downloads_placeholder = "No active downloads.".to_owned();
        let view = LibraryView::build(&server, t(NOW), "UTC");
        assert_eq!(view.summary, "Nothing downloading");
        // A failing qBittorrent must not be taken for a quiet one.
        server.downloads_placeholder = "qBittorrent: no answer".to_owned();
        let view = LibraryView::build(&server, t(NOW), "UTC");
        assert_eq!(view.summary, "qBittorrent: no answer");

        server.download_rows = vec![
            download_row("Show.S01E01.1080p", 0.999, 2_097_152, Some(190)),
            download_row("Film.2026.1080p", 0.18, 0, Some(7_800)),
            download_row("Other.S03E01.1080p", 0.03, 0, None),
            download_row("Fourth", 0.5, 0, None),
        ];
        let view = LibraryView::build(&server, t(NOW), "UTC");
        assert_eq!(view.summary, "4 downloads \u{b7} 2.0 MB/s");
        assert_eq!(view.downloads.len(), 3);
        assert_eq!(view.downloads[0].name, "Show S01E01");
        assert_eq!(view.downloads[0].detail, "99% \u{b7} 3 min");
        assert_eq!(view.downloads[2].detail, "3% \u{b7} Stalled");
        server.download_rows.truncate(1);
        let view = LibraryView::build(&server, t(NOW), "UTC");
        assert_eq!(view.summary, "1 download \u{b7} 2.0 MB/s");
    }
}
