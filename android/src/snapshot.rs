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
use crate::cli::Options;
use crate::runtime::{self, RuntimeError};

/// Snapshot output size in physical pixels.
pub const SNAPSHOT_WIDTH: u32 = 1600;
/// Snapshot output height in physical pixels.
pub const SNAPSHOT_HEIGHT: u32 = 720;
/// Portrait snapshot output width in physical pixels.
pub const PORTRAIT_WIDTH: u32 = 720;
/// Portrait snapshot output height in physical pixels.
pub const PORTRAIT_HEIGHT: u32 = 1600;
/// Target phone scale factor: 1600x720 physical is 800x360 logical.
pub const SNAPSHOT_SCALE_FACTOR: f32 = 2.0;
const LOGICAL_WIDTH: f32 = 800.0;
const LOGICAL_HEIGHT: f32 = 360.0;
const PORTRAIT_LOGICAL_WIDTH: f32 = 360.0;
const PORTRAIT_LOGICAL_HEIGHT: f32 = 800.0;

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
    UnexpectedSize {
        width: u32,
        height: u32,
        expected_width: u32,
        expected_height: u32,
    },
    /// The renderer did not draw the first frame.
    NothingRendered,
    /// The PNG file could not be written.
    Io(std::io::Error),
    /// The PNG encoder failed.
    Png(png::EncodingError),
    /// The page models could not be built.
    Runtime(RuntimeError),
}

impl fmt::Display for SnapshotError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PlatformSetup(message) => {
                write!(formatter, "failed to set up snapshot platform: {message}")
            }
            Self::Platform(error) => write!(formatter, "Slint error: {error}"),
            Self::WindowUnavailable => write!(formatter, "snapshot window was not created"),
            Self::UnexpectedSize {
                width,
                height,
                expected_width,
                expected_height,
            } => write!(
                formatter,
                "snapshot window is {width}x{height}, expected {expected_width}x{expected_height}"
            ),
            Self::NothingRendered => write!(formatter, "renderer did not draw the snapshot"),
            Self::Io(error) => write!(formatter, "cannot write PNG: {error}"),
            Self::Png(error) => write!(formatter, "cannot encode PNG: {error}"),
            Self::Runtime(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for SnapshotError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Platform(error) => Some(error),
            Self::Io(error) => Some(error),
            Self::Png(error) => Some(error),
            Self::Runtime(error) => Some(error),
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

/// Renders the page off-screen at 1600x720 or 720x1600 physical pixels and writes a PNG.
pub fn render_to_png(path: &Path, options: &Options) -> Result<(), SnapshotError> {
    let (logical_width, logical_height, width, height) = if let Some((w, h)) = options.size {
        (
            w as f32,
            h as f32,
            (w as f32 * SNAPSHOT_SCALE_FACTOR) as u32,
            (h as f32 * SNAPSHOT_SCALE_FACTOR) as u32,
        )
    } else if options.portrait {
        (
            PORTRAIT_LOGICAL_WIDTH,
            PORTRAIT_LOGICAL_HEIGHT,
            PORTRAIT_WIDTH,
            PORTRAIT_HEIGHT,
        )
    } else {
        (
            LOGICAL_WIDTH,
            LOGICAL_HEIGHT,
            SNAPSHOT_WIDTH,
            SNAPSHOT_HEIGHT,
        )
    };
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
    api_window.set_size(LogicalSize::new(logical_width, logical_height));
    let size = api_window.size();
    if size.width != width || size.height != height {
        return Err(SnapshotError::UnexpectedSize {
            width: size.width,
            height: size.height,
            expected_width: width,
            expected_height: height,
        });
    }

    let runtime = runtime::attach(&component, options).map_err(SnapshotError::Runtime)?;
    if options.page == crate::cli::Page::Settings {
        component.set_config_open(true);
    }

    api_window.request_redraw();
    let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(width, height);
    let drew = window.draw_if_needed(|renderer| {
        renderer.render(buffer.make_mut_slice(), width as usize);
    });
    if !drew {
        return Err(SnapshotError::NothingRendered);
    }

    let file = File::create(path).map_err(SnapshotError::Io)?;
    let writer = BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png_writer = encoder.write_header().map_err(SnapshotError::Png)?;
    png_writer
        .write_image_data(buffer.as_bytes())
        .map_err(SnapshotError::Png)?;
    png_writer.finish().map_err(SnapshotError::Png)?;

    drop(runtime);
    drop(component);
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::cli::Page;
    use slint::LogicalPosition;
    use slint::platform::{PointerEventButton, WindowEvent};
    use std::rc::Rc;

    fn press(window: &slint::Window, x: f32, y: f32) {
        window.dispatch_event(WindowEvent::PointerPressed {
            position: LogicalPosition::new(x, y),
            button: PointerEventButton::Left,
        });
    }

    fn move_to(window: &slint::Window, x: f32, y: f32) {
        window.dispatch_event(WindowEvent::PointerMoved {
            position: LogicalPosition::new(x, y),
        });
    }

    fn release(window: &slint::Window, x: f32, y: f32) {
        window.dispatch_event(WindowEvent::PointerReleased {
            position: LogicalPosition::new(x, y),
            button: PointerEventButton::Left,
        });
    }

    fn drag(window: &slint::Window, from: (f32, f32), to: (f32, f32)) {
        press(window, from.0, from.1);
        move_to(window, to.0, to.1);
        release(window, to.0, to.1);
    }

    #[test]
    fn pointer_gestures_work_end_to_end() {
        let window_slot: Rc<RefCell<Option<Rc<MinimalSoftwareWindow>>>> =
            Rc::new(RefCell::new(None));
        slint::platform::set_platform(Box::new(SnapshotPlatform {
            window: window_slot.clone(),
        }))
        .unwrap();
        let component = GlanceApp::new().unwrap();
        let window = window_slot
            .borrow()
            .as_ref()
            .cloned()
            .ok_or(SnapshotError::WindowUnavailable)
            .unwrap();
        let api_window: &slint::Window = &window;
        api_window
            .dispatch_event_with_result(WindowEvent::ScaleFactorChanged {
                scale_factor: SNAPSHOT_SCALE_FACTOR,
            })
            .unwrap();
        api_window.set_size(LogicalSize::new(LOGICAL_WIDTH, LOGICAL_HEIGHT));

        let options = Options {
            page: Page::Home,
            at: Some("2026-12-16T12:09:00Z".parse().unwrap()),
            ..Options::default()
        };
        let _runtime = crate::runtime::attach(&component, &options).unwrap();
        api_window.request_redraw();
        let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(SNAPSHOT_WIDTH, SNAPSHOT_HEIGHT);
        window.draw_if_needed(|renderer| {
            renderer.render(buffer.make_mut_slice(), SNAPSHOT_WIDTH as usize);
        });

        assert_eq!(component.get_page_index(), 0);
        assert_eq!(component.get_world_city().as_str(), "Home");

        // Swipe left on Home goes to World.
        drag(api_window, (600.0, 300.0), (500.0, 300.0));
        assert_eq!(component.get_page_index(), 1);
        assert_eq!(component.get_highlighted_dot(), 1);

        // Dragging in the touch band turns the dial and never changes page.
        assert_eq!(component.get_world_disc_cx(), 400.0);
        assert_eq!(component.get_world_disc_cy(), -660.0);
        assert_eq!(component.get_world_disc_r(), 782.0);
        press(api_window, 400.0, 90.0);
        move_to(api_window, 394.0, 90.0);
        move_to(api_window, 194.0, 90.0);
        release(api_window, 194.0, 90.0);
        assert_eq!(component.get_page_index(), 1);
        assert!(component.get_world_readout_away());
        assert_eq!(component.get_world_city().as_str(), "Sydney");

        // Swipe right below the dial band on World goes back to Home.
        drag(api_window, (200.0, 250.0), (300.0, 250.0));
        assert_eq!(component.get_page_index(), 0);
        assert_eq!(component.get_highlighted_dot(), 0);
    }

    #[test]
    fn portrait_layout_fits_and_responds_to_resize() {
        let window_slot: Rc<RefCell<Option<Rc<MinimalSoftwareWindow>>>> =
            Rc::new(RefCell::new(None));
        slint::platform::set_platform(Box::new(SnapshotPlatform {
            window: window_slot.clone(),
        }))
        .unwrap();
        let component = GlanceApp::new().unwrap();
        let window = window_slot
            .borrow()
            .as_ref()
            .cloned()
            .ok_or(SnapshotError::WindowUnavailable)
            .unwrap();
        let api_window: &slint::Window = &window;
        api_window
            .dispatch_event_with_result(WindowEvent::ScaleFactorChanged {
                scale_factor: SNAPSHOT_SCALE_FACTOR,
            })
            .unwrap();
        api_window.set_size(LogicalSize::new(LOGICAL_WIDTH, LOGICAL_HEIGHT));
        let options = Options {
            page: Page::World,
            at: Some("2026-12-16T12:09:00Z".parse().unwrap()),
            ..Options::default()
        };
        let _runtime = crate::runtime::attach(&component, &options).unwrap();

        assert_eq!(component.get_world_disc_cx(), 400.0);
        assert_eq!(component.get_world_disc_cy(), -660.0);
        assert_eq!(component.get_world_disc_r(), 782.0);
        assert_eq!(component.get_world_readout_y(), 0.0);

        api_window.set_size(LogicalSize::new(
            PORTRAIT_LOGICAL_WIDTH,
            PORTRAIT_LOGICAL_HEIGHT,
        ));
        api_window.request_redraw();
        let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(PORTRAIT_WIDTH, PORTRAIT_HEIGHT);
        window.draw_if_needed(|renderer| {
            renderer.render(buffer.make_mut_slice(), PORTRAIT_WIDTH as usize);
        });

        assert!((component.get_world_disc_cx() - 180.0).abs() < 1.0);
        assert!((component.get_world_disc_cy() + 34.0).abs() < 1.0);
        assert!((component.get_world_disc_r() - 232.0).abs() < 1.0);
        assert!((component.get_world_readout_y() - 62.0).abs() < 1.0);
        assert!(component.get_layout_swipe_commit() > 40.0);
    }
}
