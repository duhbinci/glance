//! Command-line options for `glance-preview`.

use std::fmt;
use std::path::PathBuf;

use glance_core::Timestamp;
use glance_core::world::validate_offset;

/// The page shown by the preview.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    /// Home clock page.
    #[default]
    Home,
    /// Downloads and the calendar of shows and movies.
    Library,
    /// World clock page.
    World,
    /// Focus Pomodoro page.
    Focus,
    /// AI Usages page.
    Claude,
    /// Ship (merged PRs and failed runs) page.
    Ship,
    /// Music playback controls page.
    Music,
    /// PC system figures page.
    System,
    /// Helper actions and All apps page.
    Shortcuts,
    /// Settings, About and update check page.
    Settings,
    /// Calendar page with current/next meeting and multi-day agenda.
    Calendar,
    /// Custom pages screen and on-phone editor.
    Custom,
}

/// Extra safe-area insets for checking notch layouts on the desktop.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InsetOverride {
    /// Extra inset on the left, in logical pixels.
    pub left: f32,
    /// Extra inset on the right, in logical pixels.
    pub right: f32,
}

/// Parsed preview options.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// Page to show or capture.
    pub page: Page,
    /// Fixed instant; when absent the preview uses the system clock.
    pub at: Option<Timestamp>,
    /// Dial offset in minutes.
    pub offset_minutes: i32,
    /// Use a 12-hour clock.
    pub twelve_hour: bool,
    /// Use Nepali digits.
    pub nepali_digits: bool,
    /// Write a PNG of the page and exit instead of opening a window.
    pub snapshot: Option<PathBuf>,
    /// Extra left and right insets added to the real safe-area insets.
    pub insets: InsetOverride,
    /// Render the preview at 720x1600 physical (360x800 logical) instead of landscape.
    pub portrait: bool,
    /// Logical window size `<width>x<height>` overriding the default phone size.
    pub size: Option<(u32, u32)>,
    /// Show the empty/no-helper state instead of sample data.
    pub empty: bool,
    /// Local data directory for saved places, weather cache and the Focus timer.
    pub data_dir: Option<PathBuf>,
    /// Optional local places settings file to load instead of the saved/default places.
    pub places: Option<PathBuf>,
    /// City code the World dial starts on, or Home when absent.
    pub world_start: Option<String>,
    /// Open the calendar accounts screen in the preview.
    pub calendar_accounts: bool,
    /// Number of sample cities to show, 1 to 12.
    pub city_count: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            page: Page::Home,
            at: None,
            offset_minutes: 0,
            twelve_hour: true,
            nepali_digits: false,
            snapshot: None,
            insets: InsetOverride::default(),
            portrait: false,
            size: None,
            empty: false,
            data_dir: None,
            places: None,
            world_start: None,
            calendar_accounts: false,
            city_count: crate::sample::DEFAULT_CITIES,
        }
    }
}

/// Errors from parsing preview arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CliError {
    /// An option was given without its value.
    MissingValue { option: &'static str },
    /// An option name is not known.
    UnknownOption { option: String },
    /// `--page` needs a known page name.
    InvalidPage { value: String },
    /// `--at` needs an RFC 3339 time.
    InvalidTime { value: String },
    /// `--offset` needs a 15-minute step between -1440 and 1440.
    InvalidOffset { value: String },
    /// `--insets` needs `<left>,<right>` non-negative numbers.
    InvalidInsets { value: String },
    /// `--cities` needs a whole number from 1 to 12.
    InvalidCities { value: String },
    /// `--size` needs `<width>x<height>` in logical pixels.
    InvalidSize { value: String },
    /// A positional argument was given.
    UnexpectedArgument { value: String },
}

impl fmt::Display for CliError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingValue { option } => write!(formatter, "{option} needs a value"),
            Self::UnknownOption { option } => write!(formatter, "unknown option: {option}"),
            Self::InvalidPage { value } => {
                write!(
                    formatter,
                    "invalid --page value (expected home, library, world, focus, claude, ship, music, system, shortcuts, settings or custom): {value}"
                )
            }
            Self::InvalidTime { value } => {
                write!(formatter, "invalid --at time (expected RFC 3339): {value}")
            }
            Self::InvalidOffset { value } => write!(
                formatter,
                "invalid --offset value (expected a 15-minute step between -1440 and 1440): {value}"
            ),
            Self::InvalidInsets { value } => write!(
                formatter,
                "invalid --insets value (expected <left>,<right> in logical pixels): {value}"
            ),
            Self::InvalidSize { value } => write!(
                formatter,
                "invalid --size value (expected <width>x<height> in logical pixels, 100 to 4000): {value}"
            ),
            Self::InvalidCities { value } => write!(
                formatter,
                "invalid --cities value (expected a whole number from 1 to 12): {value}"
            ),
            Self::UnexpectedArgument { value } => write!(formatter, "unexpected argument: {value}"),
        }
    }
}

impl std::error::Error for CliError {}

/// Parses preview arguments, without the program name.
pub fn parse_args<I>(args: I) -> Result<Options, CliError>
where
    I: IntoIterator<Item = String>,
{
    let mut options = Options::default();
    let mut args = args.into_iter();
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--page" => {
                let value = next_value(&mut args, "--page")?;
                options.page = match value.as_str() {
                    "home" => Page::Home,
                    "library" => Page::Library,
                    "world" => Page::World,
                    "focus" => Page::Focus,
                    "claude" | "usages" => Page::Claude,
                    "ship" => Page::Ship,
                    "music" => Page::Music,
                    "system" => Page::System,
                    "shortcuts" => Page::Shortcuts,
                    "settings" => Page::Settings,
                    "calendar" => Page::Calendar,
                    "custom" => Page::Custom,
                    _ => return Err(CliError::InvalidPage { value }),
                };
            }
            "--at" => {
                let value = next_value(&mut args, "--at")?;
                let instant = value
                    .parse::<Timestamp>()
                    .map_err(|_| CliError::InvalidTime {
                        value: value.clone(),
                    })?;
                options.at = Some(instant);
            }
            "--offset" => {
                let value = next_value(&mut args, "--offset")?;
                let minutes = value.parse::<i32>().map_err(|_| CliError::InvalidOffset {
                    value: value.clone(),
                })?;
                validate_offset(minutes).map_err(|_| CliError::InvalidOffset {
                    value: value.clone(),
                })?;
                options.offset_minutes = minutes;
            }
            "--twelve-hour" => options.twelve_hour = true,
            "--nepali" => options.nepali_digits = true,
            "--snapshot" => {
                let value = next_value(&mut args, "--snapshot")?;
                if value.is_empty() {
                    return Err(CliError::MissingValue {
                        option: "--snapshot",
                    });
                }
                options.snapshot = Some(PathBuf::from(value));
            }
            "--insets" => {
                let value = next_value(&mut args, "--insets")?;
                options.insets = parse_insets(&value)?;
            }
            "--portrait" => options.portrait = true,
            "--size" => {
                let value = next_value(&mut args, "--size")?;
                let parsed = value
                    .split_once('x')
                    .and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?)))
                    .filter(|(w, h)| (100..=4000).contains(w) && (100..=4000).contains(h));
                options.size = Some(parsed.ok_or(CliError::InvalidSize { value })?);
            }
            "--empty" => options.empty = true,
            "--calendar-accounts" => options.calendar_accounts = true,
            "--data-dir" => {
                let value = next_value(&mut args, "--data-dir")?;
                if value.is_empty() {
                    return Err(CliError::MissingValue {
                        option: "--data-dir",
                    });
                }
                options.data_dir = Some(PathBuf::from(value));
            }
            "--places" => {
                let value = next_value(&mut args, "--places")?;
                if value.is_empty() {
                    return Err(CliError::MissingValue { option: "--places" });
                }
                options.places = Some(PathBuf::from(value));
            }
            "--world-start" => {
                let value = next_value(&mut args, "--world-start")?;
                if value.is_empty() {
                    return Err(CliError::MissingValue {
                        option: "--world-start",
                    });
                }
                options.world_start = Some(value);
            }
            "--cities" => {
                let value = next_value(&mut args, "--cities")?;
                let count = value
                    .parse::<usize>()
                    .map_err(|_| CliError::InvalidCities {
                        value: value.clone(),
                    })?;
                if !(1..=crate::sample::MAX_CITIES).contains(&count) {
                    return Err(CliError::InvalidCities { value });
                }
                options.city_count = count;
            }
            _ if argument.starts_with('-') => {
                return Err(CliError::UnknownOption { option: argument });
            }
            _ => return Err(CliError::UnexpectedArgument { value: argument }),
        }
    }
    Ok(options)
}

fn next_value<I>(args: &mut I, option: &'static str) -> Result<String, CliError>
where
    I: Iterator<Item = String>,
{
    args.next().ok_or(CliError::MissingValue { option })
}

fn parse_insets(value: &str) -> Result<InsetOverride, CliError> {
    let invalid = || CliError::InvalidInsets {
        value: value.to_owned(),
    };
    let (left, right) = value.split_once(',').ok_or_else(invalid)?;
    if right.contains(',') {
        return Err(invalid());
    }
    let left = parse_inset_number(left).ok_or_else(invalid)?;
    let right = parse_inset_number(right).ok_or_else(invalid)?;
    Ok(InsetOverride { left, right })
}

fn parse_inset_number(text: &str) -> Option<f32> {
    let number = text.trim().parse::<f32>().ok()?;
    if number.is_finite() && number >= 0.0 {
        Some(number)
    } else {
        None
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Options, CliError> {
        parse_args(args.iter().map(|value| (*value).to_owned()))
    }

    #[test]
    fn defaults_match_the_phone_preview() {
        let options = parse(&[]).unwrap();
        assert_eq!(options.page, Page::Home);
        assert_eq!(options.at, None);
        assert_eq!(options.offset_minutes, 0);
        assert!(options.twelve_hour);
        assert!(!options.nepali_digits);
        assert_eq!(options.snapshot, None);
        assert_eq!(options.insets, InsetOverride::default());
        assert!(!options.portrait);
        assert!(!options.empty);
        assert_eq!(options.data_dir, None);
        assert_eq!(options.places, None);
        assert_eq!(options.world_start, None);
        assert!(!options.calendar_accounts);
        assert_eq!(options.city_count, 6);
    }

    #[test]
    fn parses_all_options() {
        let options = parse(&[
            "--page",
            "world",
            "--at",
            "2026-01-15T12:00:00Z",
            "--offset",
            "-765",
            "--twelve-hour",
            "--nepali",
            "--snapshot",
            "target/pictures/world.png",
            "--insets",
            "40,40",
            "--portrait",
            "--world-start",
            "DEL",
            "--cities",
            "10",
        ])
        .unwrap();
        assert_eq!(options.page, Page::World);
        assert_eq!(
            options.at,
            Some("2026-01-15T12:00:00Z".parse::<Timestamp>().unwrap())
        );
        assert_eq!(options.offset_minutes, -765);
        assert!(options.twelve_hour);
        assert!(options.nepali_digits);
        assert_eq!(
            options.snapshot,
            Some(PathBuf::from("target/pictures/world.png"))
        );
        assert_eq!(
            options.insets,
            InsetOverride {
                left: 40.0,
                right: 40.0
            }
        );
        assert!(options.portrait);
        assert_eq!(options.world_start.as_deref(), Some("DEL"));
        assert_eq!(options.city_count, 10);
    }

    #[test]
    fn refuses_bad_values() {
        assert_eq!(
            parse(&["--page", "notes"]).unwrap_err(),
            CliError::InvalidPage {
                value: "notes".to_owned()
            }
        );
        assert_eq!(
            parse(&["--at", "yesterday"]).unwrap_err(),
            CliError::InvalidTime {
                value: "yesterday".to_owned()
            }
        );
        assert_eq!(
            parse(&["--offset", "5"]).unwrap_err(),
            CliError::InvalidOffset {
                value: "5".to_owned()
            }
        );
        assert_eq!(
            parse(&["--offset", "1500"]).unwrap_err(),
            CliError::InvalidOffset {
                value: "1500".to_owned()
            }
        );
        assert_eq!(
            parse(&["--offset", "abc"]).unwrap_err(),
            CliError::InvalidOffset {
                value: "abc".to_owned()
            }
        );
        assert_eq!(
            parse(&["--cities", "0"]).unwrap_err(),
            CliError::InvalidCities {
                value: "0".to_owned()
            }
        );
        assert_eq!(
            parse(&["--cities", "13"]).unwrap_err(),
            CliError::InvalidCities {
                value: "13".to_owned()
            }
        );
        assert_eq!(
            parse(&["--insets", "40"]).unwrap_err(),
            CliError::InvalidInsets {
                value: "40".to_owned()
            }
        );
        assert_eq!(
            parse(&["--insets", "40,-2"]).unwrap_err(),
            CliError::InvalidInsets {
                value: "40,-2".to_owned()
            }
        );
        assert_eq!(
            parse(&["--insets", "40,abc"]).unwrap_err(),
            CliError::InvalidInsets {
                value: "40,abc".to_owned()
            }
        );
        assert_eq!(
            parse(&["--page"]).unwrap_err(),
            CliError::MissingValue { option: "--page" }
        );
        assert_eq!(
            parse(&["--wat"]).unwrap_err(),
            CliError::UnknownOption {
                option: "--wat".to_owned()
            }
        );
        assert_eq!(
            parse(&["extra"]).unwrap_err(),
            CliError::UnexpectedArgument {
                value: "extra".to_owned()
            }
        );
        assert_eq!(
            parse(&["--snapshot", ""]).unwrap_err(),
            CliError::MissingValue {
                option: "--snapshot"
            }
        );
        assert_eq!(
            parse(&["--world-start", ""]).unwrap_err(),
            CliError::MissingValue {
                option: "--world-start"
            }
        );
    }

    #[test]
    fn every_page_and_remaining_option_parses() {
        for (name, page) in [
            ("home", Page::Home),
            ("world", Page::World),
            ("focus", Page::Focus),
            ("claude", Page::Claude),
            ("usages", Page::Claude),
            ("ship", Page::Ship),
            ("music", Page::Music),
            ("system", Page::System),
            ("shortcuts", Page::Shortcuts),
            ("settings", Page::Settings),
            ("calendar", Page::Calendar),
            ("library", Page::Library),
            ("custom", Page::Custom),
        ] {
            assert_eq!(parse(&["--page", name]).unwrap().page, page, "{name}");
        }
        let options = parse(&[
            "--twelve-hour",
            "--nepali",
            "--empty",
            "--calendar-accounts",
            "--size",
            "720x1600",
            "--data-dir",
            "data",
            "--places",
            "places.json",
        ])
        .unwrap();
        assert!(options.twelve_hour);
        assert!(options.nepali_digits);
        assert!(options.empty);
        assert!(options.calendar_accounts);
        assert_eq!(options.size, Some((720, 1600)));
        assert_eq!(options.data_dir, Some(PathBuf::from("data")));
        assert_eq!(options.places, Some(PathBuf::from("places.json")));
        assert_eq!(
            parse(&["--size", "0x720"]).unwrap_err(),
            CliError::InvalidSize {
                value: "0x720".to_owned()
            }
        );
        assert_eq!(
            parse(&["--size", "720"]).unwrap_err(),
            CliError::InvalidSize {
                value: "720".to_owned()
            }
        );
    }

    #[test]
    fn error_messages_are_readable() {
        assert_eq!(
            parse(&["--page"]).unwrap_err().to_string(),
            "--page needs a value"
        );
        assert_eq!(
            parse(&["--wat"]).unwrap_err().to_string(),
            "unknown option: --wat"
        );
        assert_eq!(
            parse(&["--page", "notes"]).unwrap_err().to_string(),
            "invalid --page value (expected home, library, world, focus, claude, ship, music, system, shortcuts, settings or custom): notes"
        );
        assert_eq!(
            parse(&["--at", "soon"]).unwrap_err().to_string(),
            "invalid --at time (expected RFC 3339): soon"
        );
        assert_eq!(
            parse(&["--offset", "5"]).unwrap_err().to_string(),
            "invalid --offset value (expected a 15-minute step between -1440 and 1440): 5"
        );
        assert_eq!(
            parse(&["--insets", "a"]).unwrap_err().to_string(),
            "invalid --insets value (expected <left>,<right> in logical pixels): a"
        );
        assert_eq!(
            parse(&["--size", "x"]).unwrap_err().to_string(),
            "invalid --size value (expected <width>x<height> in logical pixels, 100 to 4000): x"
        );
        assert_eq!(
            parse(&["--cities", "0"]).unwrap_err().to_string(),
            "invalid --cities value (expected a whole number from 1 to 12): 0"
        );
        assert_eq!(
            parse(&["extra"]).unwrap_err().to_string(),
            "unexpected argument: extra"
        );
    }
}
