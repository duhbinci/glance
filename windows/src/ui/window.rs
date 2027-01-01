//! The main window, drawn by Slint (`shared/helper-ui`): fills its pages and reads its forms.
//!
//! Its callbacks run on the UI thread, outside the window procedures. They borrow the app state
//! with [`with_app`] and then run what that queued, like the message window does.

use std::path::{Path, PathBuf};
use std::time::Duration;

use glance_helper_ui::{
    HelperWindow, PhoneRow, ResultRow, SecretRow, capitalize, countdown_text, qr,
};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use windows::Win32::Foundation::HWND;
use zeroize::Zeroizing;

use super::forms::{
    FormValues, KIND_LABELS, Status, build_kind, grants_text, status_label, stored_name,
};
use super::stored_secrets::{ConsentOutcome, hint_for, request_consent, take_consent};
use super::{App, Runtime, defer, run_deferred, win, with_app};
use crate::config::Config;
use crate::logbuf;
use crate::runtime::{DeviceInfo, Ident, RuntimeCommand, SecretOutcome, SecretStatus};

/// The pages, in side bar order.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Pair = 1,
    Send = 2,
    Secrets = 3,
    Settings = 4,
    Logs = 5,
}

/// Longest value a phone takes.
const MAX_SECRET_BYTES: usize = 8192;

pub struct MainWindow {
    pub ui: HelperWindow,
    owner: HWND,
    data_dir: PathBuf,
    targets: Vec<Ident>,
    /// The secret on its way to a phone, kept on this PC once a phone has stored it.
    sending: Option<(String, Zeroizing<String>)>,
    log: std::rc::Rc<VecModel<SharedString>>,
    countdown: slint::Timer,
    expires_at: Option<u64>,
    pairing: bool,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn model<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(rows))
}

/// Runs `f` on the app state from a window callback, then what it queued.
fn act(f: impl FnOnce(&mut App)) {
    with_app(f);
    run_deferred();
}

/// Lets the user pick a file for one of the Settings fields.
fn browse(
    title: &'static str,
    filter: &'static [(&'static str, &'static str)],
    get: fn(&HelperWindow) -> SharedString,
    set: fn(&HelperWindow, SharedString),
) {
    // The Open dialog is modal: the app state must not be borrowed while it is up.
    let Some((owner, ui)) = with_app(|app| (app.main.hwnd(), app.main.ui.as_weak())) else {
        return;
    };
    if let Some(ui) = ui.upgrade()
        && let Some(path) = win::browse_file(owner, title, filter, &get(&ui))
    {
        set(&ui, path.display().to_string().into());
        ui.set_set_message("".into());
    }
}

impl MainWindow {
    /// Builds the window, hidden. `owner` is the message window.
    pub fn create(owner: HWND, data_dir: PathBuf) -> Result<Self, slint::PlatformError> {
        let ui = HelperWindow::new()?;
        ui.set_send_kinds(model(KIND_LABELS.map(SharedString::from).to_vec()));
        ui.window()
            .on_close_requested(|| slint::CloseRequestResponse::HideWindow);
        let log = std::rc::Rc::new(VecModel::default());
        ui.set_log_lines(ModelRc::from(log.clone()));
        let mut window = Self {
            ui,
            owner,
            data_dir,
            targets: Vec::new(),
            sending: None,
            log,
            countdown: slint::Timer::default(),
            expires_at: None,
            pairing: false,
        };
        window.set_devices(&[]);
        window.reload_log();
        window.connect();
        Ok(window)
    }

    fn connect(&self) {
        let ui = &self.ui;
        ui.on_page_opened(|page| act(|app| app.main.opened(page)));
        ui.on_escape(|| act(|app| app.main.hide()));
        ui.on_set_paused(|paused| act(|app| app.set_paused(paused)));
        ui.on_rename_phone(|id, name| {
            act(|app| {
                // An empty name brings back the phone's own.
                let name = name.trim();
                if let Some(device) = app.devices.iter().find(|device| id == device.id.as_str())
                    && name != device.name
                {
                    let id = device.id.clone();
                    app.send(RuntimeCommand::Rename(id, name.to_string()));
                }
            });
        });
        ui.on_revoke_phone(|id| {
            act(|app| {
                if let Some(device) = app.devices.iter().find(|device| id == device.id.as_str()) {
                    let id = device.id.clone();
                    app.send(RuntimeCommand::Revoke(id));
                }
            });
        });
        ui.on_remove_secret(|name| act(|app| app.main.remove_secret(&name)));
        ui.on_open_pairing(|| act(|app| app.main.open_pairing(&app.runtime)));
        ui.on_cancel_pairing(|| {
            act(|app| {
                app.send(RuntimeCommand::CancelPairing);
            });
        });
        ui.on_send_secret(|| act(|app| app.main.send_secret(&app.runtime)));
        ui.on_reveal(|name| act(|app| app.main.reveal(name.to_string())));
        ui.on_browse_adb(|| {
            browse(
                "Find adb.exe",
                &[("adb.exe", "adb.exe"), ("Programs", "*.exe")],
                HelperWindow::get_set_adb,
                HelperWindow::set_set_adb,
            );
        });
        ui.on_browse_tap(|| {
            browse(
                "Choose the Claude usage file",
                &[("JSON files", "*.json"), ("All files", "*.*")],
                HelperWindow::get_set_tap,
                HelperWindow::set_set_tap,
            );
        });
        ui.on_save_settings(|| act(App::save_settings));
        ui.on_copy_log(|| {
            act(|app| {
                let text = logbuf::global().lines().join("\r\n");
                let status = if win::copy_to_clipboard(app.main.owner, &text) {
                    "Copied."
                } else {
                    "The clipboard is busy. Try again."
                };
                app.main.ui.set_log_status(status.into());
            });
        });
        ui.on_clear_log(|| {
            act(|app| {
                logbuf::global().clear();
                app.main.reload_log();
                app.main.ui.set_log_status("".into());
            });
        });
        ui.on_open_log_folder(|| act(|app| win::open_path(&app.main.data_dir)));
    }

    /// The window's handle, or the message window's while it is not on the screen.
    pub fn hwnd(&self) -> HWND {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let handle = self.ui.window().window_handle();
        match handle.window_handle().map(|handle| handle.as_raw()) {
            Ok(RawWindowHandle::Win32(handle)) => HWND(handle.hwnd.get() as *mut _),
            _ => self.owner,
        }
    }

    pub fn hide(&self) {
        let _ = self.ui.hide();
    }

    /// Shows the window, on `page` if given.
    pub fn show(&mut self, page: Option<Page>) {
        if let Some(page) = page {
            self.ui.set_page(page as i32);
        }
        self.opened(self.ui.get_page());
        self.ui.window().set_minimized(false);
        if let Err(error) = self.ui.show() {
            tracing::warn!("could not show the window: {error}");
        }
        // The window exists once the event loop has run.
        slint::Timer::single_shot(Duration::from_millis(50), || {
            if let Some(hwnd) = with_app(|app| app.main.hwnd()) {
                win::to_front(hwnd);
            }
        });
    }

    /// A page came up: nothing revealed or said earlier stays on it.
    fn opened(&mut self, page: i32) {
        self.hide_value();
        self.ui.set_reveal_status("".into());
        self.ui.set_log_status("".into());
        self.ui.set_set_message("".into());
        if page == Page::Secrets as i32 {
            self.list_secrets();
        }
    }

    pub fn set_status(&self, status: &Status, paused: bool) {
        self.ui.set_state(status.state.into());
        self.ui.set_state_title(status.title.into());
        self.ui.set_state_detail(capitalize(&status.detail).into());
        self.ui.set_paused(paused);
    }

    // --- Phones ---

    pub fn set_devices(&mut self, devices: &[DeviceInfo]) {
        let rows: Vec<PhoneRow> = devices
            .iter()
            .map(|device| PhoneRow {
                id: device.id.as_str().into(),
                name: device.name.as_str().into(),
                online: device.connected,
                grants: capitalize(&grants_text(&device.permissions, device.provision)).into(),
            })
            .collect();
        // Replacing the rows would close a name being edited.
        let shown = self.ui.get_phones();
        if shown.row_count() != rows.len() || shown.iter().zip(&rows).any(|(old, new)| old != *new)
        {
            self.ui.set_phones(model(rows));
        }

        let kept = usize::try_from(self.ui.get_send_target())
            .ok()
            .and_then(|index| index.checked_sub(1))
            .and_then(|index| self.targets.get(index).cloned());
        let phones = devices.iter().filter(|device| device.provision);
        self.targets = phones.clone().map(|device| device.id.clone()).collect();
        let mut names = vec![SharedString::from("All phones that receive calendars")];
        names.extend(phones.map(|device| {
            let state = if device.connected {
                ""
            } else {
                " (not connected)"
            };
            SharedString::from(format!("{}{state}", device.name))
        }));
        self.ui.set_send_targets(model(names));
        let index = kept
            .and_then(|id| self.targets.iter().position(|target| *target == id))
            .and_then(|index| i32::try_from(index + 1).ok());
        self.ui.set_send_target(index.unwrap_or(0));
    }

    // --- Pairing ---

    fn open_pairing(&mut self, runtime: &Runtime) {
        self.pairing = runtime.send(RuntimeCommand::OpenPairing {
            allow_media: self.ui.get_allow_media(),
            allow_actions: self.ui.get_allow_actions(),
            allow_provision: self.ui.get_allow_secrets(),
        });
        self.ui.set_pair_status(
            if self.pairing {
                "Opening a pairing code\u{2026}"
            } else {
                "The helper is not running. See Settings."
            }
            .into(),
        );
    }

    /// A code is open: show it. It is never logged.
    pub fn on_pairing(&mut self, code: &str, address: &str, expires_at: u64, qr_payload: &str) {
        self.pairing = false;
        self.expires_at = Some(expires_at);
        self.ui.set_pair_code(code.into());
        self.ui.set_pair_address(address.into());
        self.ui
            .set_pair_qr(qr::image(qr_payload).unwrap_or_default());
        self.ui.set_pair_status("".into());
        self.ui.set_pair_open(true);
        self.tick();
        self.countdown
            .start(slint::TimerMode::Repeated, Duration::from_secs(1), || {
                act(|app| app.main.tick())
            });
    }

    fn tick(&self) {
        if let Some(expires_at) = self.expires_at {
            let text = countdown_text(expires_at.saturating_sub(now_ms()));
            self.ui.set_pair_countdown(text.into());
        }
    }

    fn close_pairing(&mut self, status: &str) {
        self.pairing = false;
        self.expires_at = None;
        self.countdown.stop();
        self.ui.set_pair_open(false);
        self.ui.set_pair_code("".into());
        self.ui.set_pair_qr(slint::Image::default());
        self.ui.set_pair_status(status.into());
    }

    pub fn on_paired(&mut self, name: &str) {
        self.close_pairing(&format!("Paired with {name}."));
    }

    pub fn on_pairing_cancelled(&mut self) {
        if self.expires_at.is_some() || self.pairing {
            self.close_pairing("The pairing code was closed.");
        }
    }

    pub fn on_error(&mut self, message: &str) {
        if self.pairing {
            self.pairing = false;
            self.ui.set_pair_status(message.into());
        }
    }

    // --- Sending secrets ---

    fn send_secret(&mut self, runtime: &Runtime) {
        let say = |text: &str| self.ui.set_send_status(text.into());
        if self.ui.get_send_busy() {
            return;
        }
        let built = build_kind(
            usize::try_from(self.ui.get_send_kind()).unwrap_or(0),
            &self.ui.get_send_name(),
            &self.ui.get_send_server(),
            &self.ui.get_send_username(),
        );
        let (kind, name) = match built {
            Ok(built) => built,
            Err(message) => return say(&message),
        };
        let value = Zeroizing::new(self.ui.get_send_value().to_string());
        if value.is_empty() {
            return say("Type the link or password to send.");
        }
        if value.len() > MAX_SECRET_BYTES {
            return say("The value is too long (at most 8192 bytes).");
        }
        let device = usize::try_from(self.ui.get_send_target())
            .ok()
            .and_then(|index| index.checked_sub(1))
            .and_then(|index| self.targets.get(index).cloned());
        let copy = (stored_name(&kind, name.as_deref()), value.clone());
        let sent = runtime.send(RuntimeCommand::SendSecret {
            kind,
            name,
            value,
            replace: self.ui.get_send_replace(),
            device,
        });
        self.sending = sent.then_some(copy);
        self.ui.set_send_value("".into());
        self.ui.set_send_results(ModelRc::default());
        self.ui.set_send_busy(sent);
        say(if sent {
            "Waiting for the phone to confirm (up to two minutes)\u{2026}"
        } else {
            "The helper is not running. See Settings."
        });
    }

    /// Keeps the secret that was just sent, if a phone took it. Gives what to add to the status.
    fn keep_sent(&mut self, results: &[SecretOutcome]) -> String {
        let Some((name, value)) = self.sending.take() else {
            return String::new();
        };
        if !results
            .iter()
            .any(|outcome| outcome.status == SecretStatus::Stored)
        {
            return String::new();
        }
        let saved = crate::secrets::save_secret(&self.data_dir, &name, &value);
        self.list_secrets();
        match saved {
            Ok(()) => format!(" Kept on this PC as {name}."),
            Err(error) => {
                tracing::error!(error, "could not keep a secret on this PC");
                format!(" Not kept on this PC: {error}.")
            }
        }
    }

    pub fn on_sent(&mut self, results: &[SecretOutcome], error: Option<&str>) {
        let stored = |outcome: &&SecretOutcome| outcome.status == SecretStatus::Stored;
        let kept = self.keep_sent(results);
        self.ui.set_send_busy(false);
        self.ui.set_send_status(
            match error {
                Some(error) => format!("Nothing was sent: {error}"),
                None => format!(
                    "Stored on {} of {} phones.{kept}",
                    results.iter().filter(stored).count(),
                    results.len()
                ),
            }
            .into(),
        );
        let rows = results.iter().map(|outcome| ResultRow {
            phone: outcome.device_name.as_str().into(),
            result: status_label(&outcome.status).into(),
            ok: stored(&outcome),
        });
        self.ui.set_send_results(model(rows.collect()));
    }

    // --- Stored secrets ---

    fn list_secrets(&self) {
        let rows = crate::secrets::list_secrets(&self.data_dir)
            .into_iter()
            .map(|name| {
                let hint = match crate::secrets::load_secret(&self.data_dir, &name) {
                    Ok(Some(value)) => hint_for(&value),
                    Ok(None) => "missing".to_string(),
                    Err(_) => "unreadable".to_string(),
                };
                SecretRow {
                    name: name.into(),
                    hint: hint.into(),
                }
            });
        self.ui.set_secrets(model(rows.collect()));
    }

    fn remove_secret(&self, name: &str) {
        self.hide_value();
        self.ui.set_reveal_status(
            match crate::secrets::delete_secret(&self.data_dir, name) {
                Ok(_) => format!("{name} was removed from this PC. Phones keep theirs."),
                Err(error) => format!("{name} was not removed: {error}."),
            }
            .into(),
        );
        self.list_secrets();
    }

    fn hide_value(&self) {
        self.ui.set_revealed_value("".into());
        self.ui.set_revealed_name("".into());
    }

    fn reveal(&self, name: String) {
        if self.ui.get_reveal_busy() {
            return;
        }
        self.hide_value();
        self.ui.set_reveal_busy(true);
        self.ui
            .set_reveal_status("Asking Windows Hello\u{2026}".into());
        request_consent(self.owner, name);
    }

    /// Windows Hello answered (`WM_HELLO`).
    pub fn on_consent(&self) {
        let Some((_, outcome)) = take_consent() else {
            return;
        };
        self.ui.set_reveal_busy(false);
        self.hide_value();
        let status = match outcome {
            ConsentOutcome::Verified(name) => {
                match crate::secrets::load_secret(&self.data_dir, &name) {
                    // The answer came after another page was opened: keep it hidden.
                    Ok(Some(_)) if self.ui.get_page() != Page::Secrets as i32 => String::new(),
                    Ok(Some(value)) => {
                        self.ui.set_revealed_value(value.as_str().into());
                        self.ui.set_revealed_name(name.into());
                        String::new()
                    }
                    Ok(None) => "This secret is no longer stored.".to_string(),
                    Err(error) => error,
                }
            }
            ConsentOutcome::Refused => {
                "Windows Hello did not verify you; the secret stays hidden.".to_string()
            }
            ConsentOutcome::NotSetup => {
                "Set up Windows Hello (Settings \u{2192} Accounts \u{2192} \
                 Sign-in options) to show secrets."
                    .to_string()
            }
            ConsentOutcome::Failed(error) => format!("Windows Hello failed: {error}"),
        };
        self.ui.set_reveal_status(status.into());
    }

    // --- Settings ---

    pub fn load_settings(&self, config: &Config, autostart: bool, path: &Path) {
        let ui = &self.ui;
        ui.set_set_name(config.name.as_str().into());
        ui.set_set_port(config.port.to_string().into());
        ui.set_set_adb(config.adb.as_str().into());
        ui.set_set_media(config.modules.media);
        ui.set_set_system(config.modules.system);
        ui.set_set_tap(
            config
                .claude_tap_file
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_default()
                .into(),
        );
        ui.set_set_paths(
            format!(
                "Settings file: {}\nData folder: {}",
                path.display(),
                config.data_dir.display()
            )
            .into(),
        );
        self.sync_toggles(config.adb_enabled, autostart);
    }

    /// Updates only the switches the tray menu can change.
    pub fn sync_toggles(&self, usb: bool, autostart: bool) {
        self.ui.set_set_usb(usb);
        self.ui.set_set_autostart(autostart);
    }

    pub fn set_settings_message(&self, text: &str) {
        self.ui.set_set_message(text.into());
    }

    pub fn settings_values(&self) -> FormValues {
        FormValues {
            name: self.ui.get_set_name().into(),
            port: self.ui.get_set_port().into(),
            adb: self.ui.get_set_adb().into(),
            media: self.ui.get_set_media(),
            system: self.ui.get_set_system(),
            usb: self.ui.get_set_usb(),
            tap: self.ui.get_set_tap().into(),
        }
    }

    // --- Log ---

    fn reload_log(&self) {
        let mut lines = logbuf::global().lines();
        lines.reverse();
        let lines: Vec<SharedString> = lines.iter().map(|line| line.trim_end().into()).collect();
        self.log.set_vec(lines);
    }

    /// Adds the newest line at the top.
    pub fn append_log(&self, line: &str) {
        self.log.insert(0, line.trim_end().into());
        if self.log.row_count() > logbuf::CAPACITY {
            self.log.remove(self.log.row_count() - 1);
        }
    }
}

/// Queues showing the window; safe while the app state is borrowed.
pub fn show_later(page: Option<Page>) {
    defer(move || {
        with_app(|app| app.main.show(page));
    });
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    use slint::platform::{Platform, PlatformError, WindowAdapter};
    use slint::{Rgb8Pixel, SharedPixelBuffer, language::ColorScheme};

    use super::*;
    use crate::runtime::Permissions;
    use crate::ui::forms;

    const SIZE: (u32, u32) = (980, 660);

    struct Offscreen(Rc<MinimalSoftwareWindow>);

    impl Platform for Offscreen {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
            Ok(self.0.clone())
        }
    }

    fn device(id: &str, name: &str, connected: bool, provision: bool) -> DeviceInfo {
        DeviceInfo {
            id: Ident::parse(id).unwrap(),
            name: name.to_string(),
            permissions: Permissions {
                view: true,
                media: true,
                actions: provision,
            },
            provision,
            connected,
        }
    }

    fn draw(window: &MinimalSoftwareWindow) -> SharedPixelBuffer<Rgb8Pixel> {
        let mut buffer = SharedPixelBuffer::new(SIZE.0, SIZE.1);
        window.request_redraw();
        window.draw_if_needed(|renderer| {
            renderer.render(buffer.make_mut_slice(), SIZE.0 as usize);
        });
        buffer
    }

    /// Fills every page and draws it. With `GLANCE_HELPER_PREVIEW` set to a folder, the pictures
    /// are written there.
    #[test]
    fn every_page_shows_what_it_is_given() {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Offscreen(window.clone()))).unwrap();
        let folder = std::env::temp_dir().join(format!("glance-window-{}", std::process::id()));
        let mut main = MainWindow::create(HWND::default(), folder.clone()).unwrap();
        window.set_size(slint::PhysicalSize::new(SIZE.0, SIZE.1));
        main.ui.show().unwrap();

        main.set_devices(&[
            device("phone-1", "Desk phone", true, true),
            device("phone-2", "Old tablet", false, false),
        ]);
        assert_eq!(main.ui.get_phones().row_count(), 2);
        let first = main.ui.get_phones().row_data(0).unwrap();
        assert_eq!(first.grants, "Music, shortcuts, calendars");
        // Only phones that may receive calendars are offered, after "All".
        assert_eq!(main.ui.get_send_targets().row_count(), 2);
        main.ui.set_send_target(1);
        main.set_devices(&[
            device("phone-0", "New phone", true, true),
            device("phone-1", "Desk phone", true, true),
        ]);
        assert_eq!(
            main.ui.get_send_target(),
            2,
            "the choice stays on its phone"
        );

        let listen = "127.0.0.1:47801".parse().ok();
        let phones = [("A1".to_string(), true)];
        main.set_status(
            &forms::status(listen, false, true, &phones, None, None),
            false,
        );
        assert_eq!(main.ui.get_state_title(), "Sharing");
        main.load_settings(
            &Config::with_defaults(folder.clone()),
            true,
            Path::new("helper.toml"),
        );
        assert_eq!(main.settings_values().port, "47801");
        // A secret is kept once a phone has stored it, and only then.
        let answer = |status| {
            [SecretOutcome {
                device_id: Ident::parse("phone-1").unwrap(),
                device_name: "Desk phone".to_string(),
                status,
            }]
        };
        let sending = || {
            Some((
                "calendar-link".to_string(),
                Zeroizing::new("https://cal.example/a.ics".to_string()),
            ))
        };
        main.sending = sending();
        main.on_sent(&answer(SecretStatus::NoAnswer), None);
        assert!(crate::secrets::list_secrets(&folder).is_empty());
        main.sending = sending();
        main.on_sent(&answer(SecretStatus::Stored), None);
        assert!(main.sending.is_none());
        assert_eq!(main.ui.get_secrets().row_count(), 1);
        assert!(main.ui.get_send_status().contains("Kept on this PC"));
        let kept = crate::secrets::load_secret(&folder, "calendar-link").unwrap();
        assert_eq!(kept.unwrap().as_str(), "https://cal.example/a.ics");
        main.remove_secret("calendar-link");
        assert_eq!(main.ui.get_secrets().row_count(), 0);

        main.ui.set_secrets(model(vec![SecretRow {
            name: "calendar-link-Work".into(),
            hint: "\u{2022}\u{2022}\u{2022}\u{2022}4f2a".into(),
        }]));
        for line in ["12:00:01 INFO started", "12:00:02 INFO phone connected"] {
            main.append_log(line);
        }
        let newest = main.ui.get_log_lines().row_data(0).unwrap();
        assert_eq!(newest, "12:00:02 INFO phone connected");

        let target = std::env::var_os("GLANCE_HELPER_PREVIEW").map(PathBuf::from);
        let main = RefCell::new(main);
        let shoot = |name: &str| {
            draw(&window);
            std::thread::sleep(Duration::from_millis(250));
            slint::platform::update_timers_and_animations();
            let image = draw(&window);
            let first = image.as_slice()[0];
            assert!(
                image.as_slice().iter().any(|pixel| *pixel != first),
                "{name} is blank"
            );
            if let Some(target) = &target {
                let file = std::fs::File::create(target.join(format!("{name}.png"))).unwrap();
                let mut encoder = png::Encoder::new(file, SIZE.0, SIZE.1);
                encoder.set_color(png::ColorType::Rgb);
                let mut writer = encoder.write_header().unwrap();
                writer.write_image_data(image.as_bytes()).unwrap();
            }
        };
        for (scheme, name) in [(ColorScheme::Light, "light"), (ColorScheme::Dark, "dark")] {
            main.borrow().ui.set_scheme(scheme);
            for page in 0..6 {
                main.borrow().ui.set_page(page);
                shoot(&format!("{name}-{page}"));
            }
            main.borrow().ui.set_page(Page::Pair as i32);
            main.borrow_mut().on_pairing(
                "ABCD-EFGH",
                "127.0.0.1:47801",
                now_ms() + 299_000,
                "glance://pair?code=ABCDEFGH&address=127.0.0.1:47801",
            );
            assert!(main.borrow().ui.get_pair_open());
            shoot(&format!("{name}-code"));
            main.borrow_mut().on_paired("Desk phone");
            assert_eq!(main.borrow().ui.get_pair_code(), "");
            assert_eq!(
                main.borrow().ui.get_pair_status(),
                "Paired with Desk phone."
            );
        }
        let _ = std::fs::remove_dir_all(folder);
    }
}
