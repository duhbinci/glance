//! Fills the shared window (`shared/helper-ui`). Questions to the helper run on threads of their
//! own; their answers come back through the event loop.

use std::os::unix::net::UnixStream;
use std::rc::Rc;
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use glance_helper_ui::{HelperWindow, PhoneRow, capitalize, countdown_text, qr};
use glance_protocol::PairingOffer;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel, Weak};

use crate::client::{self, Outcome, Phone, Status, Trouble};
use crate::host;
use crate::settings::{self, Form};

pub const PAIR: i32 = 1;
pub const SETTINGS: i32 = 4;
const LOG: i32 = 5;

/// How often the helper is asked how it is.
const PACE: Duration = Duration::from_secs(2);
/// A helper that just started may take this long to answer.
const PATIENCE: Duration = Duration::from_secs(12);

/// What the threads and the window share.
struct Shared {
    page: AtomicI32,
    /// Counts pairing codes, so a late answer cannot touch a newer one.
    pairing: AtomicU32,
    /// The connection that keeps the open code alive, and when the code ends.
    open_code: Mutex<Option<(UnixStream, Instant)>>,
    /// Until then a silent helper is only starting.
    starting: Mutex<Instant>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One look at the helper.
struct Look {
    status: Result<Status, Trouble>,
    phones: Vec<Phone>,
    log: Option<Vec<String>>,
}

fn look(with_log: bool) -> Look {
    let socket = host::socket();
    let status = client::status(&socket);
    let phones = match &status {
        Ok(_) => client::phones(&socket).unwrap_or_default(),
        Err(_) => Vec::new(),
    };
    let log = with_log.then(|| client::log(&socket).unwrap_or_else(|_| host::last_log()));
    Look {
        status,
        phones,
        log,
    }
}

/// The dot, the title and the words under it.
fn state_words(
    status: &Result<Status, Trouble>,
    starting: bool,
) -> (&'static str, &'static str, String) {
    match status {
        Ok(status) => {
            let phones = match status.connected_phones {
                0 => "No phone is connected.".to_string(),
                1 => "1 phone is connected.".to_string(),
                count => format!("{count} phones are connected."),
            };
            ("good", "Sharing", phones)
        }
        Err(_) if starting => ("paused", "Starting", "The helper is starting.".to_string()),
        Err(Trouble::Gone) => (
            "bad",
            "Not running",
            "The helper does not answer. The log says why.".to_string(),
        ),
        Err(Trouble::Said(text)) => ("bad", "Something is wrong", capitalize(text)),
    }
}

fn show_look(ui: &HelperWindow, look: &Look, starting: bool) {
    let (state, title, detail) = state_words(&look.status, starting);
    ui.set_state(state.into());
    ui.set_state_title(title.into());
    ui.set_state_detail(detail.into());
    // While the helper is away its phones are unknown, not gone.
    if look.status.is_ok() {
        let rows: Vec<PhoneRow> = look
            .phones
            .iter()
            .map(|phone| PhoneRow {
                id: phone.id.as_str().into(),
                name: phone.name.as_str().into(),
                online: phone.connected,
                grants: if phone.permissions.media {
                    "Figures and music"
                } else {
                    "Figures"
                }
                .into(),
            })
            .collect();
        let shown = ui.get_phones();
        // Replacing the rows would close an open question.
        if shown.row_count() != rows.len() || shown.iter().zip(&rows).any(|(old, new)| old != *new)
        {
            ui.set_phones(ModelRc::new(VecModel::from(rows)));
        }
    }
    if let Some(log) = &look.log {
        let lines = ui.get_log_lines();
        let newest_first = log.iter().rev().map(|line| line.trim_end());
        if lines.row_count() != log.len()
            || lines
                .iter()
                .zip(newest_first.clone())
                .any(|(old, new)| old != new)
        {
            let lines: Vec<SharedString> = newest_first.map(SharedString::from).collect();
            ui.set_log_lines(ModelRc::new(VecModel::from(lines)));
        }
    }
}

/// Runs `work` on a thread and `then` with its result on the window.
fn off_thread<T: Send + 'static>(
    ui: &Weak<HelperWindow>,
    work: impl FnOnce() -> T + Send + 'static,
    then: impl FnOnce(&HelperWindow, T) + Send + 'static,
) {
    let ui = ui.clone();
    std::thread::spawn(move || {
        let result = work();
        let _ = ui.upgrade_in_event_loop(move |ui| then(&ui, result));
    });
}

fn refresh(ui: &Weak<HelperWindow>, shared: &Arc<Shared>) {
    let with_log = shared.page.load(Ordering::Relaxed) == LOG;
    let shared = Arc::clone(shared);
    off_thread(
        ui,
        move || look(with_log),
        move |ui, look| show_look(ui, &look, Instant::now() < *lock(&shared.starting)),
    );
}

/// Sets what this kind of computer offers.
fn describe(ui: &HelperWindow) {
    ui.set_font("".into());
    ui.set_mono_font(if host::MAC { "Menlo" } else { "monospace" }.into());
    ui.set_computer(if host::MAC { "Mac" } else { "computer" }.into());
    ui.set_connect_hint("Put the phone on the same network".into());
    ui.set_autostart_text("Start when I log in".into());
    ui.set_has_pause(false);
    ui.set_has_rename(false);
    ui.set_has_music(host::MAC);
    ui.set_has_shortcuts(false);
    ui.set_has_secrets(false);
    ui.set_has_usb(false);
    ui.set_has_ai_switch(true);
    // The Mac's menu bar app has that switch.
    ui.set_has_autostart(!host::MAC);
    ui.set_has_log_tools(false);
    ui.set_state("paused".into());
    ui.set_state_title("Starting".into());
}

// --- Settings ---

fn load_settings(ui: &HelperWindow) {
    let path = host::config_path();
    ui.set_set_paths(format!("Settings file: {}", path.display()).into());
    let form = std::fs::read_to_string(&path)
        .map_err(|_| "The helper has not written its settings yet.".to_string())
        .and_then(|text| settings::read(&text));
    match form {
        Ok(form) => {
            ui.set_set_name(form.name.into());
            ui.set_set_port(form.port.into());
            ui.set_set_system(form.system);
            ui.set_set_media(form.media);
            ui.set_set_ai(form.ai);
        }
        Err(error) => ui.set_set_message(error.into()),
    }
    if !host::MAC {
        off_thread(&ui.as_weak(), host::autostart, |ui, on| {
            ui.set_set_autostart(on);
        });
    }
}

/// Writes the form and has the helper take it up; a file the helper refuses is put back.
fn save(form: &Form, autostart: bool) -> Result<(), String> {
    let path = host::config_path();
    let old = std::fs::read_to_string(&path)
        .map_err(|_| "The helper has not written its settings yet.".to_string())?;
    let new = settings::apply(&old, form)?;
    // Asked first: the new file may say otherwise.
    let socket = host::socket();
    let write = |text: &str| {
        host::write(&path, text)
            .map_err(|error| format!("Could not write {}: {error}", path.display()))
    };
    if new != old {
        write(&new)?;
        match client::restart(&socket) {
            Ok(()) => {}
            Err(Trouble::Gone) => host::start_helper()?,
            Err(Trouble::Said(error)) => {
                write(&old)?;
                return Err(error);
            }
        }
    }
    if !host::MAC && host::autostart() != autostart {
        host::set_autostart(autostart)?;
    }
    Ok(())
}

// --- Pairing ---

fn cancel_code(shared: &Shared) {
    shared.pairing.fetch_add(1, Ordering::Relaxed);
    if let Some((connection, _)) = lock(&shared.open_code).take() {
        let _ = connection.shutdown(std::net::Shutdown::Both);
    }
}

fn close_code(ui: &HelperWindow, status: &str) {
    ui.set_pair_open(false);
    ui.set_pair_code("".into());
    ui.set_pair_qr(slint::Image::default());
    ui.set_pair_status(status.into());
}

fn show_code(ui: &HelperWindow, uri: &str) -> bool {
    let Ok(offer) = PairingOffer::parse(uri) else {
        close_code(ui, "The helper sent a code this window cannot read.");
        return false;
    };
    ui.set_pair_code(offer.code.display().into());
    ui.set_pair_address(offer.addresses.first().cloned().unwrap_or_default().into());
    ui.set_pair_qr(qr::image(uri).unwrap_or_default());
    ui.set_pair_status("".into());
    ui.set_pair_open(true);
    true
}

fn outcome_words(outcome: &Result<Outcome, Trouble>) -> String {
    match outcome {
        Ok(outcome) if outcome.status == "paired" => format!("Paired with {}.", outcome.name),
        Ok(outcome) if outcome.status == "expired" => "The code expired.".to_string(),
        Ok(_) => "The pairing code was closed.".to_string(),
        Err(error) => format!("{}.", capitalize(&error.to_string())),
    }
}

fn open_code(ui: &HelperWindow, shared: &Arc<Shared>) {
    cancel_code(shared);
    let number = shared.pairing.load(Ordering::Relaxed);
    let media = ui.get_has_music() && ui.get_allow_media();
    ui.set_pair_status("Opening a pairing code\u{2026}".into());
    let (ui, shared) = (ui.as_weak(), Arc::clone(shared));
    std::thread::spawn(move || {
        let (mut control, offer) = match client::pair(&host::socket(), media) {
            Ok(open) => open,
            Err(error) => {
                let _ = ui.upgrade_in_event_loop(move |ui| {
                    close_code(&ui, &outcome_words(&Err(error)));
                });
                return;
            }
        };
        let until = Instant::now() + Duration::from_millis(offer.remaining_ms);
        {
            let mut open = lock(&shared.open_code);
            if shared.pairing.load(Ordering::Relaxed) != number {
                return;
            }
            *open = control.handle().map(|handle| (handle, until));
        }
        let _ = ui.upgrade_in_event_loop(move |ui| {
            if show_code(&ui, &offer.uri) {
                ui.set_pair_countdown(countdown_text(offer.remaining_ms).into());
            }
        });
        let outcome = control.next::<Outcome>();
        let _ = ui.upgrade_in_event_loop(move |ui| {
            if shared.pairing.load(Ordering::Relaxed) == number {
                *lock(&shared.open_code) = None;
                close_code(&ui, &outcome_words(&outcome));
                refresh(&ui.as_weak(), &shared);
            }
        });
    });
}

fn tick(ui: &HelperWindow, shared: &Shared) {
    if let Some((_, until)) = &*lock(&shared.open_code) {
        let left = until.saturating_duration_since(Instant::now());
        let left = u64::try_from(left.as_millis()).unwrap_or(u64::MAX);
        ui.set_pair_countdown(countdown_text(left).into());
    }
}

// --- The window ---

fn connect(ui: &HelperWindow, shared: &Arc<Shared>) {
    let weak = ui.as_weak();
    // Runs a handler with the window and the shared state.
    let with = |handler: fn(&HelperWindow, &Arc<Shared>)| {
        let (weak, shared) = (weak.clone(), Arc::clone(shared));
        move || {
            if let Some(ui) = weak.upgrade() {
                handler(&ui, &shared);
            }
        }
    };
    let opened = with(|ui, shared| {
        ui.set_log_status("".into());
        ui.set_set_message("".into());
        if ui.get_page() == SETTINGS {
            load_settings(ui);
        }
        refresh(&ui.as_weak(), shared);
    });
    {
        let shared = Arc::clone(shared);
        ui.on_page_opened(move |page| {
            shared.page.store(page, Ordering::Relaxed);
            opened();
        });
    }
    ui.on_escape(with(|ui, _| {
        let _ = ui.hide();
    }));
    {
        let (weak, shared) = (weak.clone(), Arc::clone(shared));
        ui.on_revoke_phone(move |id| {
            let shared = Arc::clone(&shared);
            off_thread(
                &weak,
                move || client::revoke(&host::socket(), &id),
                move |ui, _| refresh(&ui.as_weak(), &shared),
            );
        });
    }
    ui.on_open_pairing(with(open_code));
    ui.on_cancel_pairing(with(|ui, shared| {
        cancel_code(shared);
        close_code(ui, "The pairing code was closed.");
    }));
    ui.on_open_settings_file(|| host::open_file(&host::config_path()));
    ui.on_save_settings(with(|ui, shared| {
        let form = Form {
            name: ui.get_set_name().into(),
            port: ui.get_set_port().into(),
            system: ui.get_set_system(),
            media: ui.get_set_media(),
            ai: ui.get_set_ai(),
        };
        let autostart = ui.get_set_autostart();
        ui.set_set_message("Saving\u{2026}".into());
        *lock(&shared.starting) = Instant::now() + PATIENCE;
        off_thread(
            &ui.as_weak(),
            move || save(&form, autostart),
            |ui, result| {
                let message = match result {
                    Ok(()) => "Saved.".to_string(),
                    Err(error) => capitalize(&error),
                };
                ui.set_set_message(message.into());
            },
        );
    }));
    ui.on_copy_log(with(|ui, _| {
        let lines: Vec<SharedString> = ui.get_log_lines().iter().collect();
        let text: Vec<&str> = lines.iter().rev().map(SharedString::as_str).collect();
        ui.invoke_copy_text(text.join("\n").into());
        ui.set_log_status("Copied.".into());
    }));
}

fn build() -> Result<(HelperWindow, Arc<Shared>), slint::PlatformError> {
    let ui = HelperWindow::new()?;
    describe(&ui);
    let shared = Arc::new(Shared {
        page: AtomicI32::new(0),
        pairing: AtomicU32::new(0),
        open_code: Mutex::new(None),
        starting: Mutex::new(Instant::now() + PATIENCE),
    });
    connect(&ui, &shared);
    Ok((ui, shared))
}

/// Shows the window until it is closed; the helper goes on without it.
pub fn run(page: i32) -> Result<(), slint::PlatformError> {
    let _ = slint::set_xdg_app_id("glance-helper");
    let (ui, shared) = build()?;
    ui.set_page(page);
    ui.invoke_page_opened(page);
    // A first look decides whether the helper has to be started.
    off_thread(
        &ui.as_weak(),
        || match client::status(&host::socket()) {
            Err(Trouble::Gone) => host::start_helper(),
            _ => Ok(()),
        },
        |ui, result| {
            if let Err(error) = result {
                ui.set_log_status(capitalize(&error).into());
            }
        },
    );
    let timers = Rc::new((slint::Timer::default(), slint::Timer::default()));
    {
        let (weak, shared) = (ui.as_weak(), Arc::clone(&shared));
        timers.0.start(slint::TimerMode::Repeated, PACE, move || {
            refresh(&weak, &shared);
        });
    }
    {
        let (weak, shared) = (ui.as_weak(), Arc::clone(&shared));
        let second = Duration::from_secs(1);
        timers.1.start(slint::TimerMode::Repeated, second, move || {
            if let Some(ui) = weak.upgrade() {
                tick(&ui, &shared);
            }
        });
    }
    let result = ui.run();
    cancel_code(&shared);
    result
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::cell::RefCell;
    use std::path::PathBuf;

    use glance_protocol::Permissions;
    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    use slint::platform::{Clipboard, Platform, PlatformError, WindowAdapter};
    use slint::{Rgb8Pixel, SharedPixelBuffer, language::ColorScheme};

    use super::*;

    const SIZE: (u32, u32) = (980, 660);

    thread_local! {
        static COPIED: RefCell<String> = const { RefCell::new(String::new()) };
    }

    struct Offscreen(Rc<MinimalSoftwareWindow>);

    impl Platform for Offscreen {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
            Ok(self.0.clone())
        }
        fn set_clipboard_text(&self, text: &str, _clipboard: Clipboard) {
            COPIED.with(|copied| *copied.borrow_mut() = text.to_string());
        }
    }

    /// Fills every page and draws it. With `GLANCE_HELPER_PREVIEW` set to a folder, the pictures
    /// are written there.
    #[test]
    fn every_page_shows_what_it_is_given() {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Offscreen(window.clone()))).unwrap();
        let (ui, _shared) = build().unwrap();
        window.set_size(slint::PhysicalSize::new(SIZE.0, SIZE.1));
        ui.show().unwrap();

        let phone = |id: &str, name: &str, media, connected| Phone {
            id: id.into(),
            name: name.into(),
            permissions: Permissions {
                view: true,
                media,
                actions: false,
            },
            connected,
        };
        let seen = Look {
            status: Ok(Status {
                connected_phones: 1,
            }),
            phones: vec![
                phone("p1", "Desk phone", true, true),
                phone("p2", "Old tablet", false, false),
            ],
            log: Some(vec!["first".into(), "second".into()]),
        };
        show_look(&ui, &seen, false);
        assert_eq!(ui.get_state_title(), "Sharing");
        assert_eq!(ui.get_phones().row_count(), 2);
        assert_eq!(ui.get_log_lines().row_data(0).unwrap(), "second");
        ui.invoke_copy_log();
        COPIED.with(|copied| assert_eq!(*copied.borrow(), "first\nsecond"));

        // A helper that went away keeps its phones on the page.
        let gone = Look {
            status: Err(Trouble::Gone),
            phones: Vec::new(),
            log: None,
        };
        show_look(&ui, &gone, true);
        assert_eq!(ui.get_state_title(), "Starting");
        show_look(&ui, &gone, false);
        assert_eq!(ui.get_state_title(), "Not running");
        assert_eq!(ui.get_phones().row_count(), 2);
        show_look(&ui, &seen, false);

        ui.set_set_name("Desk".into());
        ui.set_set_port("47800".into());
        ui.set_set_system(true);
        ui.set_set_ai(true);
        ui.set_set_paths("Settings file: ~/.config/glance-helper/config.toml".into());

        let target = std::env::var_os("GLANCE_HELPER_PREVIEW").map(PathBuf::from);
        let shoot = |name: &str| {
            let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(SIZE.0, SIZE.1);
            for wait in [250, 0] {
                window.request_redraw();
                window.draw_if_needed(|renderer| {
                    renderer.render(buffer.make_mut_slice(), SIZE.0 as usize);
                });
                std::thread::sleep(Duration::from_millis(wait));
                slint::platform::update_timers_and_animations();
            }
            let first = buffer.as_slice()[0];
            assert!(
                buffer.as_slice().iter().any(|pixel| *pixel != first),
                "{name} is blank"
            );
            if let Some(target) = &target {
                let file = std::fs::File::create(target.join(format!("{name}.png"))).unwrap();
                let mut encoder = png::Encoder::new(file, SIZE.0, SIZE.1);
                encoder.set_color(png::ColorType::Rgb);
                let mut writer = encoder.write_header().unwrap();
                writer.write_image_data(buffer.as_bytes()).unwrap();
            }
        };
        let offer = PairingOffer {
            helper_id: glance_protocol::Ident::parse("h0").unwrap(),
            name: "Desk".into(),
            addresses: vec!["192.0.2.10:47800".into()],
            fingerprint: [7; 32],
            code: glance_protocol::PairingCode::from_random(1),
        };
        for (scheme, name) in [(ColorScheme::Light, "light"), (ColorScheme::Dark, "dark")] {
            ui.set_scheme(scheme);
            for page in [0, PAIR, SETTINGS, LOG] {
                ui.set_page(page);
                shoot(&format!("{name}-{page}"));
            }
            ui.set_page(PAIR);
            assert!(show_code(&ui, &offer.to_uri().unwrap()));
            assert_eq!(ui.get_pair_address(), "192.0.2.10:47800");
            ui.set_pair_countdown(countdown_text(119_000).into());
            shoot(&format!("{name}-code"));
            let paired = Outcome {
                status: "paired".into(),
                name: "Desk phone".into(),
            };
            close_code(&ui, &outcome_words(&Ok(paired)));
            assert_eq!(ui.get_pair_status(), "Paired with Desk phone.");
            assert_eq!(ui.get_pair_code(), "");
        }
        assert!(!show_code(&ui, "glance://nonsense"));
    }
}
