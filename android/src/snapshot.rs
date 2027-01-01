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

    // Settle the first layout before applying preview state: viewport changes
    // reapply the live page values and would overwrite the preview.
    api_window.request_redraw();
    let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(width, height);
    window.draw_if_needed(|renderer| {
        renderer.render(buffer.make_mut_slice(), width as usize);
    });
    if preview_hook(&component, options.at) {
        // The states change what is shown: start their animations, then draw the end of them.
        api_window.request_redraw();
        window.draw_if_needed(|renderer| {
            renderer.render(buffer.make_mut_slice(), width as usize);
        });
        std::thread::sleep(std::time::Duration::from_millis(600));
        slint::platform::update_timers_and_animations();
    }

    api_window.request_redraw();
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

/// Preview-only states for design checks, chosen with `GLANCE_PREVIEW_STATE`
/// (comma list): `music` fills the Music page with a sample track and cover, `opencode` shows
/// sample OpenCode Go usage on the AI Usages page, `usages-one`, `usages-two`
/// and `usages-pinned` show three sample providers there (all but the first with a sample week of
/// activity, `usages-activity` only that), `system` shows sample helper figures,
/// `worst` fills every page with the longest, shortest and largest data that can arrive
/// (`worst-server` the server screen), `one` with single items,
/// `sessions` and `ship` fill those pages with sample GitHub data, `locked` shows the padlock, `lift` holds the page halfway to Home, `lock` is the clock over a locked phone, `sources` the computers in Settings and on Shortcuts,
/// `weather` gives Home sample weather, `overcast` an overcast sky, `provision` opens the "Add a calendar?" confirmation with sample values.
fn preview_hook(ui: &GlanceApp, at: Option<glance_core::Timestamp>) -> bool {
    let Ok(states) = std::env::var("GLANCE_PREVIEW_STATE") else {
        return false;
    };
    preview_states(ui, &states, at.unwrap_or_else(glance_core::Timestamp::now));
    true
}

fn preview_states(ui: &GlanceApp, states: &str, now: glance_core::Timestamp) {
    for state in states.split(',') {
        match state.trim() {
            "worst" => crate::worst::apply(ui, now),
            "locked" => ui.set_page_locked(true),
            "worst-server" => crate::worst::apply_server(ui),
            "one" => crate::worst::apply_one(ui, now),
            _ => {}
        }
        if let "library" | "library-quiet" = state.trim() {
            crate::library::preview(ui, now, state.trim() == "library-quiet");
        }
        if let "night" | "lock" = state.trim() {
            ui.set_night_open(true);
            ui.set_night_bright(state.trim() == "lock");
        }
        if state.trim() == "lift" {
            ui.set_lift_page(ui.get_page_index());
            ui.set_lift_drag(0.35);
            ui.set_lift_held(true);
        }
        if state.trim() == "sources" {
            crate::server_ui::preview_sources(ui);
        }
        // "settings-2-clocks" is the World clocks submenu of the third group.
        if let Some(place) = state.trim().strip_prefix("settings-") {
            let (group, sub) = place.split_once('-').unwrap_or((place, ""));
            ui.set_config_group(group.parse().unwrap_or_default());
            ui.set_config_sub(sub.into());
        }
        if state.trim() == "provision" {
            crate::provision_ui::preview(ui);
        }
        if state.trim() == "restore" {
            crate::restore_ui::preview(ui);
        }
        if state.trim() == "weather" {
            ui.set_home_temp("14\u{b0}".into());
            ui.set_home_cond("Partly cloudy".into());
            ui.set_home_mood("partly".into());
            ui.set_home_detail("high 18\u{b0}, low 6\u{b0}".into());
        }
        if state.trim() == "overcast" {
            ui.set_home_mood("overcast".into());
        }
        if state.trim() == "opencode" || state.trim().starts_with("usages-") {
            crate::work::apply_preview_usages(ui, state.trim(), now);
        }
        if state.trim() == "system" {
            crate::pages::apply_preview_system(ui);
        }
        if state.trim() == "sessions" {
            crate::work::apply_preview_sessions(ui, glance_core::Timestamp::now());
        }
        if state.trim() == "ship" {
            crate::work::apply_preview_ship(ui, glance_core::Timestamp::now());
        }
        // Sample loudness for the played part: use with `music`.
        if state.trim() == "levels" {
            let bins: Vec<Option<u8>> = (0..crate::ridge::BINS)
                .map(|bin| {
                    let at = bin as f32;
                    let swell = (at * 0.16).sin() * 16.0 + (at * 0.9).sin() * 9.0;
                    (bin < 46).then_some((62.0 + swell + (at * 2.3).cos() * 5.0) as u8)
                })
                .collect();
            crate::ridge::show(ui, Some(("Sample", "", &bins)));
        }
        if state.trim() == "server" {
            crate::server_ui::preview(ui);
        }
        if state.trim() == "music" {
            ui.set_music_source("Spotify".into());
            let title = std::env::var("GLANCE_PREVIEW_TITLE")
                .unwrap_or_else(|_| "Paper Lanterns".to_owned());
            ui.set_music_title(title.into());
            ui.set_music_artist("The Tidepools".into());
            ui.set_music_album("Low Light".into());
            ui.set_music_progress(0.38);
            ui.set_music_time("-03:33".into());
            ui.set_music_ends("Ends at 02:39 PM".into());
            ui.set_music_playing(true);
            ui.set_music_has_track(true);
            ui.set_music_volume(0.62);
            let mut cover = SharedPixelBuffer::<Rgb8Pixel>::new(160, 160);
            for (index, pixel) in cover.make_mut_slice().iter_mut().enumerate() {
                let (x, y) = ((index % 160) as u8, (index / 160) as u8);
                *pixel = Rgb8Pixel {
                    r: 20 + x / 2,
                    g: 40 + y / 3,
                    b: 120 + x / 2,
                };
            }
            // `GLANCE_PREVIEW_COVER` names a JPEG to use as the album cover.
            if let Some(real) = std::env::var_os("GLANCE_PREVIEW_COVER")
                .and_then(|path| std::fs::read(path).ok())
                .and_then(|jpeg| crate::pages::decode_jpeg(&jpeg))
            {
                cover = real;
            }
            ui.set_music_ambient(slint::Image::from_rgb8(crate::pages::ambient(&cover)));
            ui.set_music_cover(slint::Image::from_rgb8(cover));
            ui.set_music_has_cover(true);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::cli::Page;
    use slint::platform::{PointerEventButton, WindowEvent};
    use slint::{LogicalPosition, Model, ModelRc, VecModel};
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
        assert_eq!(component.get_world_city().as_str(), "Kathmandu");

        // Swipe left on Home goes to Music, then on to Calendar and World.
        drag(api_window, (600.0, 300.0), (500.0, 300.0));
        assert_eq!(component.get_page_index(), 5);
        assert_eq!(component.get_highlighted_dot(), 1);
        drag(api_window, (600.0, 300.0), (500.0, 300.0));
        assert_eq!(component.get_page_index(), 1);
        assert_eq!(component.get_highlighted_dot(), 2);
        drag(api_window, (600.0, 300.0), (500.0, 300.0));
        assert_eq!(component.get_page_index(), 2);
        assert_eq!(component.get_highlighted_dot(), 3);

        // Dragging in the touch band turns the dial and never changes page.
        assert_eq!(component.get_world_disc_cx(), 400.0);
        assert_eq!(component.get_world_disc_cy(), -660.0);
        assert_eq!(component.get_world_disc_r(), 782.0);
        press(api_window, 400.0, 90.0);
        move_to(api_window, 394.0, 90.0);
        move_to(api_window, 194.0, 90.0);
        release(api_window, 194.0, 90.0);
        assert_eq!(component.get_page_index(), 2);
        assert!(component.get_world_readout_away());
        assert_eq!(component.get_world_city().as_str(), "Sydney");

        // Swipe right below the dial band on World goes back through Calendar and Music to Home.
        drag(api_window, (200.0, 250.0), (300.0, 250.0));
        assert_eq!(component.get_page_index(), 1);
        drag(api_window, (200.0, 250.0), (300.0, 250.0));
        assert_eq!(component.get_page_index(), 5);
        drag(api_window, (200.0, 250.0), (300.0, 250.0));
        assert_eq!(component.get_page_index(), 0);
        assert_eq!(component.get_highlighted_dot(), 0);

        // The pages are a ring: back from Home comes the last page, and on from there Home.
        drag(api_window, (200.0, 250.0), (300.0, 250.0));
        assert_eq!(component.get_page_index(), 8, "Focus is the last page");
        drag(api_window, (600.0, 300.0), (500.0, 300.0));
        assert_eq!(component.get_page_index(), 0);

        // Dragging up from the bottom edge goes Home; from further up it does nothing.
        drag(api_window, (600.0, 300.0), (500.0, 300.0));
        assert_eq!(component.get_page_index(), 5);
        drag(api_window, (400.0, 200.0), (400.0, 60.0));
        assert_eq!(component.get_page_index(), 5);
        drag(api_window, (400.0, 350.0), (400.0, 200.0));
        assert_eq!(component.get_page_index(), 0);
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

        // The plus beside the city name opens the place editor.
        assert!(!component.get_config_open());
        let (x, y) = (
            component.get_layout_world_add_cx(),
            component.get_layout_world_add_cy(),
        );
        assert!(x < PORTRAIT_LOGICAL_WIDTH && y < PORTRAIT_LOGICAL_HEIGHT);
        press(api_window, x, y);
        release(api_window, x, y);
        assert!(component.get_config_open(), "Add city did not open places");
    }

    #[test]
    fn page_settings_hide_pages_and_turn_off_art() {
        let dir = std::env::temp_dir().join(format!(
            "glance-page-settings-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(glance_core::settings::SETTINGS_FILE),
            br#"{"schema":3,"clock":{},"updates":{},"pages":{"hidden":["world","focus"],"plain":["home"]}}"#,
        )
        .unwrap();
        let window_slot: Rc<RefCell<Option<Rc<MinimalSoftwareWindow>>>> =
            Rc::new(RefCell::new(None));
        slint::platform::set_platform(Box::new(SnapshotPlatform {
            window: window_slot.clone(),
        }))
        .unwrap();
        let component = GlanceApp::new().unwrap();
        let options = Options {
            page: Page::Ship,
            data_dir: Some(dir.clone()),
            ..Options::default()
        };
        let _runtime = crate::runtime::attach(&component, &options).unwrap();

        let slots = component.get_page_slots();
        assert_eq!(slots.row_count(), 10);
        for (index, expected) in [
            (0, 0),
            (1, 2),
            (2, -1000),
            (3, 3),
            (4, 4),
            (5, 1),
            (6, 5),
            (7, 7),
            (8, -1000),
            (9, 6),
        ] {
            assert_eq!(slots.row_data(index), Some(expected), "slot {index}");
        }
        let art = component.get_page_art();
        assert_eq!(art.row_count(), 10);
        assert!(!art.row_data(0).unwrap(), "Home art is off");
        assert!(art.row_data(1).unwrap(), "Calendar art is on");
        assert!((component.get_page_position() - 4.0).abs() < 1e-6);
        assert_eq!(component.get_page_index(), 4);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn preview_states_fill_every_sample_page() {
        let window_slot: Rc<RefCell<Option<Rc<MinimalSoftwareWindow>>>> =
            Rc::new(RefCell::new(None));
        slint::platform::set_platform(Box::new(SnapshotPlatform {
            window: window_slot.clone(),
        }))
        .unwrap();
        let component = GlanceApp::new().unwrap();
        preview_states(
            &component,
            "system,sessions,ship,server,opencode,music,provision",
            glance_core::Timestamp::now(),
        );
        assert_eq!(component.get_system_cpu_value().as_str(), "23");
        assert_eq!(component.get_sessions_working().as_str(), "2");
        assert_eq!(component.get_ship_shipped().row_count(), 4);
        assert!(component.get_server_open());
        assert_eq!(component.get_server_download_rows().row_count(), 2);
        assert_eq!(component.get_usage_featured().row_count(), 1);
        assert_eq!(component.get_music_title().as_str(), "Paper Lanterns");
        assert!(component.get_provision_open());
    }

    #[test]
    fn the_worst_data_keeps_its_figures_readable() {
        let ui = crate::test_platform::test_ui();
        preview_states(&ui, "worst,worst-server", glance_core::Timestamp::now());
        let row = ui.get_ship_shipped().row_data(1).unwrap();
        assert_eq!(row.subtitle.as_str(), "x #1 \u{b7} 1 min ago");
        let row = ui.get_ship_shipped().row_data(0).unwrap();
        assert!(row.source.ends_with("\u{2026} #184213"), "{}", row.source);
        assert_eq!(ui.get_ship_shipped().row_count(), 4);
        preview_states(&ui, "one", glance_core::Timestamp::now());
        assert_eq!(ui.get_ship_failed().row_count(), 1);
    }

    #[test]
    fn logs_overlay_renders_in_portrait() {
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
        api_window.set_size(LogicalSize::new(
            PORTRAIT_LOGICAL_WIDTH,
            PORTRAIT_LOGICAL_HEIGHT,
        ));
        component.set_logs_open(true);
        component.set_logs_has_entries(true);
        component.set_logs_entries(ModelRc::new(VecModel::from(vec![
            crate::ui::LogEntryView {
                time: "12:09:31".into(),
                category: "calendar".into(),
                message: "A long synchronization error message wraps inside the portrait row instead of extending beyond the screen.".into(),
            },
            crate::ui::LogEntryView {
                time: "12:10:02".into(),
                category: "network".into(),
                message: "The helper disconnected; reconnecting.".into(),
            },
        ])));

        api_window.request_redraw();
        let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(PORTRAIT_WIDTH, PORTRAIT_HEIGHT);
        let drew = window.draw_if_needed(|renderer| {
            renderer.render(buffer.make_mut_slice(), PORTRAIT_WIDTH as usize);
        });

        assert!(drew, "portrait Logs overlay did not render");
        assert!(component.get_logs_open());
    }

    #[test]
    fn render_to_png_writes_a_png_file() {
        let path = std::env::temp_dir().join(format!(
            "glance-render-test-{}-{}.png",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_file(&path);
        render_to_png(&path, &Options::default()).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));
        let _ = std::fs::remove_file(&path);
    }

    struct ClockPlatform(Rc<std::cell::Cell<std::time::Duration>>);

    impl Platform for ClockPlatform {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
            Ok(MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer))
        }

        fn duration_since_start(&self) -> std::time::Duration {
            self.0.get()
        }
    }

    #[test]
    fn marquee_scrolls_left_to_the_end_then_returns() {
        slint::slint! {
            #[edition = "1.19"]
            import { Marquee } from "../ui/components.slint";
            export component MarqueeProbe inherits Window {
                out property <length> long-x: long.text-x;
                out property <length> short-x: short.text-x;
                long := Marquee {
                    width: 100px;
                    height: 20px;
                    font-size: 14px;
                    text: "A title that is far too long to fit inside one hundred pixels";
                }
                short := Marquee {
                    y: 20px;
                    width: 100px;
                    height: 20px;
                    font-size: 14px;
                    text: "Hi";
                }
            }
        }

        let clock = Rc::new(std::cell::Cell::new(std::time::Duration::ZERO));
        slint::platform::set_platform(Box::new(ClockPlatform(clock.clone()))).unwrap();
        let probe = MarqueeProbe::new().unwrap();
        probe.show().unwrap();

        let (mut leftmost, mut rightmost, mut returned) = (0.0_f32, 0.0_f32, false);
        for _ in 0..600 {
            clock.set(clock.get() + std::time::Duration::from_millis(100));
            slint::platform::update_timers_and_animations();
            let x = probe.get_long_x();
            returned |= leftmost < -100.0 && x == 0.0;
            leftmost = leftmost.min(x);
            rightmost = rightmost.max(x);
            assert_eq!(probe.get_short_x(), 0.0, "short text moved");
        }

        assert!(
            leftmost < -100.0,
            "long text never scrolled left: {leftmost}"
        );
        assert_eq!(rightmost, 0.0, "long text slid right");
        assert!(returned, "long text did not return to the start");
    }
}
