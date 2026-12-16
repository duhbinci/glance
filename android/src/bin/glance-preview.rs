use std::fmt;
use std::process::ExitCode;

use glance_android::GlanceApp;
use glance_android::cli::{self, Options};
use glance_android::model::{home_view, world_view};
use glance_android::sample;
use glance_android::snapshot::{self, SnapshotError};
use glance_android::timer::MinuteTimer;
use glance_core::Timestamp;
use glance_core::clock::{ClockError, ClockModel, ClockOptions};
use glance_core::world::{WorldError, WorldModel};
use slint::platform::WindowEvent;
use slint::{ComponentHandle, PhysicalSize};

fn main() -> ExitCode {
    let options = match cli::parse_args(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("glance-preview: {error}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(error) = run(options) {
        eprintln!("glance-preview: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[derive(Debug)]
enum RunError {
    Clock(ClockError),
    World(WorldError),
    Platform(slint::PlatformError),
    Snapshot(SnapshotError),
}

impl fmt::Display for RunError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Clock(error) => write!(formatter, "{error}"),
            Self::World(error) => write!(formatter, "{error}"),
            Self::Platform(error) => write!(formatter, "Slint error: {error}"),
            Self::Snapshot(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for RunError {}

fn run(options: Options) -> Result<(), RunError> {
    let clock_options = ClockOptions {
        twelve_hour: options.twelve_hour,
        nepali_digits: options.nepali_digits,
    };
    let now = options.at.unwrap_or_else(Timestamp::now);
    let cities = sample::sample_cities(options.city_count);
    let clock_model =
        ClockModel::from_instant(now, sample::HOME_ZONE, clock_options).map_err(RunError::Clock)?;
    let world_model = WorldModel::from_instant(
        now,
        sample::HOME_ZONE,
        &cities,
        clock_options,
        options.offset_minutes,
    )
    .map_err(RunError::World)?;

    // Keep both page models in Slint-ready form before rendering or opening the window.
    let _home = home_view(&clock_model);
    let _world = world_view(&world_model, options.nepali_digits);
    let _ = (options.page, options.insets);

    if let Some(path) = &options.snapshot {
        snapshot::render_to_png(path).map_err(RunError::Snapshot)?;
        return Ok(());
    }
    run_live(&options)
}

fn run_live(options: &Options) -> Result<(), RunError> {
    let ui = GlanceApp::new().map_err(RunError::Platform)?;
    ui.show().map_err(RunError::Platform)?;
    let window = ui.window();
    window
        .dispatch_event_with_result(WindowEvent::ScaleFactorChanged {
            scale_factor: snapshot::SNAPSHOT_SCALE_FACTOR,
        })
        .map_err(RunError::Platform)?;
    window.set_size(PhysicalSize::new(
        snapshot::SNAPSHOT_WIDTH,
        snapshot::SNAPSHOT_HEIGHT,
    ));

    let clock_options = ClockOptions {
        twelve_hour: options.twelve_hour,
        nepali_digits: options.nepali_digits,
    };
    let cities = sample::sample_cities(options.city_count);
    let _minute_timer = if options.at.is_none() {
        let offset_minutes = options.offset_minutes;
        Some(MinuteTimer::start(move || {
            let now = Timestamp::now();
            let _ = ClockModel::from_instant(now, sample::HOME_ZONE, clock_options);
            let _ = WorldModel::from_instant(
                now,
                sample::HOME_ZONE,
                &cities,
                clock_options,
                offset_minutes,
            );
        }))
    } else {
        None
    };

    slint::run_event_loop().map_err(RunError::Platform)?;
    if let Some(timer) = _minute_timer {
        timer.stop();
    }
    Ok(())
}
