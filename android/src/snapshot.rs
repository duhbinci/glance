//! Off-screen rendering of a page to a PNG without a display server.

use std::cell::RefCell;
use std::fmt;
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;
use std::rc::Rc;

use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, PlatformError, WindowAdapter, WindowEvent};
use slint::{LogicalSize, Rgb8Pixel, SharedPixelBuffer};

use crate::GlanceApp;

/// Snapshot output size in physical pixels.
pub const SNAPSHOT_WIDTH: u32 = 1600;
/// Snapshot output height in physical pixels.
pub const SNAPSHOT_HEIGHT: u32 = 720;
/// Target phone scale factor: 1600x720 physical is 800x360 logical.
pub const SNAPSHOT_SCALE_FACTOR: f32 = 2.0;
const LOGICAL_WIDTH: f32 = 800.0;
const LOGICAL_HEIGHT: f32 = 360.0;

/// Errors while writing a snapshot.
#[derive(Debug)]
pub enum SnapshotError {
    /// Slint could not install the headless platform.
    PlatformSetup(String),
    /// Slint reported a platform error.
    Platform(PlatformError),
    /// No window was created for the component.
    WindowUnavailable,
    /// The window size did not match the target phone.
    UnexpectedSize { width: u32, height: u32 },
    /// The renderer did not draw the first frame.
    NothingRendered,
    /// The PNG file could not be written.
    Io(std::io::Error),
    /// The PNG encoder failed.
    Png(png::EncodingError),
}

impl fmt::Display for SnapshotError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PlatformSetup(message) => {
                write!(formatter, "failed to set up snapshot platform: {message}")
            }
            Self::Platform(error) => write!(formatter, "Slint error: {error}"),
            Self::WindowUnavailable => write!(formatter, "snapshot window was not created"),
            Self::UnexpectedSize { width, height } => write!(
                formatter,
                "snapshot window is {width}x{height}, expected {SNAPSHOT_WIDTH}x{SNAPSHOT_HEIGHT}"
            ),
            Self::NothingRendered => write!(formatter, "renderer did not draw the snapshot"),
            Self::Io(error) => write!(formatter, "cannot write PNG: {error}"),
            Self::Png(error) => write!(formatter, "cannot encode PNG: {error}"),
        }
    }
}

impl std::error::Error for SnapshotError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Platform(error) => Some(error),
            Self::Io(error) => Some(error),
            Self::Png(error) => Some(error),
            _ => None,
        }
    }
}

struct SnapshotPlatform {
    window: Rc<RefCell<Option<Rc<MinimalSoftwareWindow>>>>,
}

impl Platform for SnapshotPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        *self.window.borrow_mut() = Some(window.clone());
        Ok(window)
    }
}

/// Renders the page off-screen at 1600x720 physical pixels and writes a PNG.
pub fn render_to_png(path: &Path) -> Result<(), SnapshotError> {
    let window_slot: Rc<RefCell<Option<Rc<MinimalSoftwareWindow>>>> = Rc::new(RefCell::new(None));
    slint::platform::set_platform(Box::new(SnapshotPlatform {
        window: window_slot.clone(),
    }))
    .map_err(|error| SnapshotError::PlatformSetup(error.to_string()))?;

    let component = GlanceApp::new().map_err(SnapshotError::Platform)?;
    let window = window_slot
        .borrow()
        .as_ref()
        .cloned()
        .ok_or(SnapshotError::WindowUnavailable)?;

    let api_window: &slint::Window = &window;
    api_window
        .dispatch_event_with_result(WindowEvent::ScaleFactorChanged {
            scale_factor: SNAPSHOT_SCALE_FACTOR,
        })
        .map_err(SnapshotError::Platform)?;
    api_window.set_size(LogicalSize::new(LOGICAL_WIDTH, LOGICAL_HEIGHT));
    let size = api_window.size();
    if size.width != SNAPSHOT_WIDTH || size.height != SNAPSHOT_HEIGHT {
        return Err(SnapshotError::UnexpectedSize {
            width: size.width,
            height: size.height,
        });
    }

    api_window.request_redraw();
    let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(SNAPSHOT_WIDTH, SNAPSHOT_HEIGHT);
    let drew = window.draw_if_needed(|renderer| {
        renderer.render(buffer.make_mut_slice(), SNAPSHOT_WIDTH as usize);
    });
    if !drew {
        return Err(SnapshotError::NothingRendered);
    }

    let file = File::create(path).map_err(SnapshotError::Io)?;
    let writer = BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, SNAPSHOT_WIDTH, SNAPSHOT_HEIGHT);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png_writer = encoder.write_header().map_err(SnapshotError::Png)?;
    png_writer
        .write_image_data(buffer.as_bytes())
        .map_err(SnapshotError::Png)?;
    png_writer.finish().map_err(SnapshotError::Png)?;

    drop(component);
    Ok(())
}
