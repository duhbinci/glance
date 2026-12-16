use std::fmt;
use std::process::ExitCode;

use glance_android::GlanceApp;
use glance_android::cli::{self, Options};
use glance_android::runtime::{self, RuntimeError};
use glance_android::snapshot::{self, SnapshotError};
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
    Runtime(RuntimeError),
    Platform(slint::PlatformError),
    Snapshot(SnapshotError),
}

impl fmt::Display for RunError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Runtime(error) => write!(formatter, "{error}"),
            Self::Platform(error) => write!(formatter, "Slint error: {error}"),
            Self::Snapshot(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for RunError {}

fn run(options: Options) -> Result<(), RunError> {
    if let Some(path) = &options.snapshot {
        snapshot::render_to_png(path, &options).map_err(RunError::Snapshot)?;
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
    let _runtime = runtime::attach(&ui, options).map_err(RunError::Runtime)?;
    slint::run_event_loop().map_err(RunError::Platform)?;
    Ok(())
}
