//! The tray app: single instance, notification icon, main window, and the runtime plumbing.
//!
//! **Threads.** Everything here runs on the UI thread. The runtime's event callback (on runtime
//! threads) only pushes onto an mpsc channel and posts `WM_RUNTIME` to the hidden message window;
//! the UI thread drains the channel.
//!
//! **State.** The app state lives in a thread-local `RefCell`. The message window's procedure and
//! the main window's callbacks borrow it with
//! `try_borrow_mut`, so a message that arrives while a handler is running (Win32 sends some
//! messages synchronously) falls back to the default handling instead of panicking. Anything
//! modal (message boxes, the tray menu, the Open dialog) or anything that re-enters the window
//! procedure in a way that matters is queued with [`defer`] and run once the borrow is released.

#![allow(unsafe_code)]

mod forms;
mod icon;
mod stored_secrets;
mod tray;
mod win;
mod window;

use std::cell::RefCell;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use windows::Win32::Devices::Usb::GUID_DEVINTERFACE_USB_DEVICE;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AllocConsole, AttachConsole, GetStdHandle, STD_ERROR_HANDLE,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, DBT_DEVICEARRIVAL, DBT_DEVICEREMOVECOMPLETE,
    DBT_DEVTYP_DEVICEINTERFACE, DEV_BROADCAST_DEVICEINTERFACE_W, DEVICE_NOTIFY_WINDOW_HANDLE,
    DefWindowProcW, DestroyWindow, FindWindowW, GetSystemMetrics, HDEVNOTIFY, RegisterClassExW,
    RegisterDeviceNotificationW, RegisterWindowMessageW, SM_CXSMICON, UnregisterDeviceNotification,
    WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_DEVICECHANGE, WM_ENDSESSION, WM_LBUTTONUP,
    WM_QUERYENDSESSION, WM_TIMER, WNDCLASSEXW,
};
use windows::core::{PCWSTR, w};

use crate::config::{self, Config};
use crate::runtime::{self, RuntimeCommand, RuntimeEvent, RuntimeHandle};
use crate::{adb, autostart, logbuf};
use glance_helper_ui::capitalize;
use icon::Icon;
use window::{MainWindow, Page, show_later};

/// Notification-icon callback.
const WM_TRAY: u32 = WM_APP + 1;
/// "Show the main window" (posted by a second launch).
const WM_SHOW: u32 = WM_APP + 2;
/// Runtime events are waiting in the channel.
const WM_RUNTIME: u32 = WM_APP + 3;
/// Windows Hello verification finished; the secrets page shows the result.
const WM_HELLO: u32 = WM_APP + 5;

const MESSAGE_CLASS: &str = "GlanceHelper.MessageWindow";
const MUTEX_NAME: PCWSTR = w!("Local\\GlanceHelper.SingleInstance");
const TIMER_DRAIN: usize = 41;
const SHUTDOWN_LIMIT: Duration = Duration::from_secs(10);
/// The same when Windows shuts down: it reports programs that take 5 s as blocking the shutdown.
const SESSION_END_LIMIT: Duration = Duration::from_secs(2);

/// The runtime handle, if it is running.
pub struct Runtime(Option<RuntimeHandle>);

impl Runtime {
    /// Queues a command; false when the runtime is not running.
    pub fn send(&self, command: RuntimeCommand) -> bool {
        self.0.as_ref().is_some_and(|handle| handle.send(command))
    }
}

/// Everything the UI thread knows.
pub struct App {
    msg_hwnd: HWND,
    main: MainWindow,
    runtime: Runtime,
    events: Receiver<RuntimeEvent>,
    pending: Arc<AtomicBool>,
    config: Config,
    config_path: PathBuf,
    taskbar_created: u32,
    tray_icon: Icon,
    listen: Option<SocketAddr>,
    devices: Vec<runtime::DeviceInfo>,
    adb_devices: Vec<(String, bool)>,
    adb_error: Option<String>,
    paused: bool,
    autostart: bool,
    last_error: Option<String>,
    usb_notify: Option<HDEVNOTIFY>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static DEFERRED: RefCell<Vec<Box<dyn FnOnce()>>> = const { RefCell::new(Vec::new()) };
}

/// Runs `f` on the app state, or returns None when it is busy (or not created yet).
pub fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| {
        let mut guard = cell.try_borrow_mut().ok()?;
        guard.as_mut().map(f)
    })
}

/// Queues `f` to run after the current handler has released the app state.
pub fn defer(f: impl FnOnce() + 'static) {
    DEFERRED.with(|queue| queue.borrow_mut().push(Box::new(f)));
}

/// Runs queued work, unless a handler further up the stack still holds the state.
fn run_deferred() {
    loop {
        let free = APP.with(|cell| cell.try_borrow_mut().is_ok());
        if !free {
            return;
        }
        let batch = DEFERRED.with(|queue| std::mem::take(&mut *queue.borrow_mut()));
        if batch.is_empty() {
            return;
        }
        for work in batch {
            work();
        }
    }
}

/// Starts the tray app and runs until Exit. `console` attaches a console for debug logs.
pub fn run(console: bool) -> ExitCode {
    if console {
        attach_console();
    }
    let Some(instance) = SingleInstance::acquire() else {
        SingleInstance::wake_first();
        return ExitCode::SUCCESS;
    };
    logbuf::init(console);
    tracing::info!("glance-helper {} starting", env!("CARGO_PKG_VERSION"));

    let (config, config_path, config_error) = match load_config() {
        Ok(loaded) => loaded,
        Err(message) => {
            win::error_box(None, &message);
            return ExitCode::FAILURE;
        }
    };

    let small = system_metric(SM_CXSMICON, 16);
    if !register_class() {
        win::error_box(None, "Could not register the Glance Helper window.");
        return ExitCode::FAILURE;
    }
    let msg_hwnd = win::create_hidden(MESSAGE_CLASS, "Glance Helper");
    if msg_hwnd.is_invalid() {
        win::error_box(None, "Could not create the Glance Helper window.");
        return ExitCode::FAILURE;
    }

    // Runtime events: queue them and wake the UI thread (once per batch).
    let usb_notify = register_usb_notifications(msg_hwnd);
    let (sender, events) = channel::<RuntimeEvent>();
    let pending = Arc::new(AtomicBool::new(false));
    let wake = Arc::clone(&pending);
    let target = msg_hwnd.0 as isize;
    let started = runtime::start(config.clone(), move |event| {
        let _ = sender.send(event);
        if !wake.swap(true, Ordering::AcqRel) {
            win::post_raw(target, WM_RUNTIME, 0, 0);
        }
    });
    let mut start_error = None;
    let handle = match started {
        Ok(handle) => Some(handle),
        Err(error) if error.message().contains("already using") => {
            tracing::warn!("{error}");
            win::error_box(
                None,
                "Another Glance helper is already running for this account (it holds the helper \
                 lock). Close it first, then start Glance Helper again.",
            );
            destroy(msg_hwnd);
            return ExitCode::FAILURE;
        }
        Err(error) => {
            tracing::warn!("helper did not start: {error}");
            start_error = Some(error.to_string());
            None
        }
    };

    match autostart::enable_on_first_run(&config.data_dir) {
        Ok(true) => tracing::info!("first run: Start with Windows turned on"),
        Ok(false) => {}
        Err(error) => tracing::warn!("could not set up Start with Windows: {error}"),
    }

    let main = match MainWindow::create(msg_hwnd, config.data_dir.clone()) {
        Ok(main) => main,
        Err(error) => {
            win::error_box(
                None,
                &format!("Could not create the Glance Helper window: {error}"),
            );
            if let Some(handle) = handle {
                handle.shutdown(SHUTDOWN_LIMIT);
            }
            destroy(msg_hwnd);
            return ExitCode::FAILURE;
        }
    };

    // SAFETY: the name is a static null-terminated string.
    let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    let tray_icon = Icon::new(small);
    let paused = config.paused;
    let app = App {
        msg_hwnd,
        main,
        runtime: Runtime(handle),
        events,
        pending,
        config,
        config_path,
        taskbar_created,
        tray_icon,
        listen: None,
        devices: Vec::new(),
        adb_devices: Vec::new(),
        adb_error: None,
        paused,
        autostart: autostart::is_enabled(),
        last_error: None,
        usb_notify,
    };
    APP.with(|cell| *cell.borrow_mut() = Some(app));
    with_app(|app| {
        app.add_tray_icon();
        app.main
            .load_settings(&app.config, app.autostart, &app.config_path);
        app.refresh_status();
    });

    if let Some(message) = config_error.or(start_error) {
        show_later(Some(Page::Settings));
        defer(move || {
            with_app(|app| {
                app.main.set_settings_message(&format!(
                    "Glance Helper could not start sharing: {message}"
                ));
            });
        });
        run_deferred();
    }

    if let Err(error) = slint::run_event_loop_until_quit() {
        tracing::warn!("the window system stopped: {error}");
    }

    APP.with(|cell| cell.borrow_mut().take());
    drop(instance);
    tracing::info!("glance-helper stopped");
    ExitCode::SUCCESS
}

/// Loads (or creates) the config. A broken file falls back to defaults plus an error to show.
fn load_config() -> Result<(Config, PathBuf, Option<String>), String> {
    let path = config::default_config_path()?;
    match config::load_or_create_config(&path) {
        Ok(config) => Ok((config, path, None)),
        Err(error) => {
            let data_dir = config::default_data_dir()?;
            tracing::warn!("config not loaded: {error}");
            Ok((
                Config::with_defaults(data_dir),
                path,
                Some(format!(
                    "{error}; using defaults until you save the settings"
                )),
            ))
        }
    }
}

fn system_metric(
    index: windows::Win32::UI::WindowsAndMessaging::SYSTEM_METRICS_INDEX,
    fallback: u32,
) -> u32 {
    // SAFETY: plain query.
    u32::try_from(unsafe { GetSystemMetrics(index) })
        .ok()
        .filter(|size| *size > 0)
        .unwrap_or(fallback)
}

/// Attaches the parent's console (or a new one) for debug logs, unless stderr already goes
/// somewhere (redirected to a file or pipe).
fn attach_console() {
    // SAFETY: plain queries and console calls without pointers.
    unsafe {
        if let Ok(handle) = GetStdHandle(STD_ERROR_HANDLE)
            && !handle.is_invalid()
            && !handle.0.is_null()
        {
            return;
        }
        if AttachConsole(ATTACH_PARENT_PROCESS).is_err() {
            let _ = AllocConsole();
        }
    }
}

/// The named mutex that keeps one tray app per session.
struct SingleInstance(HANDLE);

impl SingleInstance {
    /// None when another instance already holds the mutex.
    fn acquire() -> Option<Self> {
        // SAFETY: the name is a static null-terminated string; the last error is read right after
        // the call, before anything else can change it.
        unsafe {
            let handle = CreateMutexW(None, false, MUTEX_NAME).ok()?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(handle);
                return None;
            }
            Some(Self(handle))
        }
    }

    /// Tells the running instance to show its window.
    fn wake_first() {
        let class = win::wide(MESSAGE_CLASS);
        // SAFETY: the class name buffer outlives the call; posting to the found window only
        // copies integers. AllowSetForegroundWindow lets the first instance come to the front.
        unsafe {
            if let Ok(hwnd) = FindWindowW(PCWSTR(class.as_ptr()), PCWSTR::null()) {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                win::post(hwnd, WM_SHOW, 0, 0);
            }
        }
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        // SAFETY: the handle came from CreateMutexW and is closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn register_class() -> bool {
    let name = win::wide(MESSAGE_CLASS);
    let class = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(message_proc),
        hInstance: win::instance(),
        lpszClassName: PCWSTR(name.as_ptr()),
        ..Default::default()
    };
    // SAFETY: the class name outlives the call (Win32 copies it); the window procedure is an
    // `extern "system"` function.
    unsafe { RegisterClassExW(&class) != 0 }
}

fn destroy(hwnd: HWND) {
    // SAFETY: a window created on this thread.
    let _ = unsafe { DestroyWindow(hwnd) };
}

/// Stops the runtime, removes the icon and ends the message loop.
fn exit_app() {
    let Some((handle, msg_hwnd, usb_notify)) = with_app(|app| {
        app.main.hide();
        (app.runtime.0.take(), app.msg_hwnd, app.usb_notify.take())
    }) else {
        return;
    };
    if let Some(notify) = usb_notify {
        // SAFETY: the handle came from RegisterDeviceNotificationW and is unregistered once.
        unsafe {
            let _ = UnregisterDeviceNotification(notify);
        }
    }
    if let Some(handle) = handle {
        let limit = if adb::session_ending() {
            SESSION_END_LIMIT
        } else {
            SHUTDOWN_LIMIT
        };
        if handle.shutdown(limit) {
            tracing::info!("runtime stopped");
        } else {
            tracing::warn!("runtime did not stop within {}s", limit.as_secs());
        }
    }
    tray::remove(msg_hwnd);
    tracing::info!("tray icon removed");
    destroy(msg_hwnd);
    let _ = slint::quit_event_loop();
}

impl App {
    /// Sends a command, noting in the status line when the runtime is not running.
    pub fn send(&mut self, command: RuntimeCommand) -> bool {
        let sent = self.runtime.send(command);
        if !sent {
            self.last_error = Some("the helper is not running".to_string());
            self.refresh_status();
        }
        sent
    }

    fn usb_ok(&self) -> bool {
        self.config.adb_enabled
            && self.adb_error.is_none()
            && !self.paused
            && self.runtime.0.is_some()
    }

    fn connected_phones(&self) -> usize {
        self.devices
            .iter()
            .filter(|device| device.connected)
            .count()
    }

    fn tooltip(&self) -> String {
        tray::tooltip(self.connected_phones(), self.usb_ok(), self.paused)
    }

    fn add_tray_icon(&mut self) {
        if tray::add(self.msg_hwnd, WM_TRAY, self.tray_icon.0, &self.tooltip()) {
            tracing::info!("tray icon added");
        } else {
            tracing::warn!("could not add the tray icon (is Explorer running?)");
        }
    }

    fn refresh_status(&mut self) {
        let status = forms::status(
            self.listen,
            self.paused,
            self.config.adb_enabled,
            &self.adb_devices,
            self.adb_error.as_deref(),
            self.last_error.as_deref(),
        );
        self.main.set_status(&status, self.paused);
        tray::update(self.msg_hwnd, WM_TRAY, self.tray_icon.0, &self.tooltip());
    }

    /// Saves the config file after a tray toggle (so a later Settings save starts from it).
    fn persist_config(&mut self) {
        if let Err(error) = config::save_config(&self.config_path, &self.config) {
            tracing::warn!("could not save the config: {error}");
            self.last_error = Some(error);
        }
    }

    fn set_autostart(&mut self, on: bool) {
        let result = if on {
            autostart::enable()
        } else {
            autostart::disable()
        };
        if let Err(error) = result {
            self.last_error = Some(error);
        }
        self.autostart = autostart::is_enabled();
        self.main
            .sync_toggles(self.config.adb_enabled, self.autostart);
    }

    fn drain_events(&mut self) {
        self.pending.store(false, Ordering::Release);
        while let Ok(event) = self.events.try_recv() {
            self.handle_event(event);
        }
    }

    fn handle_event(&mut self, event: RuntimeEvent) {
        match event {
            RuntimeEvent::Started { listen } => {
                self.listen = Some(listen);
                self.last_error = None;
            }
            RuntimeEvent::Pairing {
                code,
                address,
                expires_at,
                qr_payload,
            } => {
                self.main
                    .on_pairing(&code, &address, expires_at, &qr_payload);
                return;
            }
            RuntimeEvent::PairingDone { device } => {
                self.main.on_paired(&device.name);
                return;
            }
            RuntimeEvent::PairingCancelled => {
                self.main.on_pairing_cancelled();
                return;
            }
            RuntimeEvent::Devices(devices) => {
                self.main.set_devices(&devices);
                self.devices = devices;
            }
            RuntimeEvent::AdbState { devices, error } => {
                self.adb_devices = devices;
                self.adb_error = error;
            }
            RuntimeEvent::SecretResult { results, error } => {
                self.main.on_sent(&results, error.as_deref());
                return;
            }
            RuntimeEvent::Paused(paused) => {
                self.paused = paused;
                self.config.paused = paused;
                if paused {
                    self.listen = None;
                }
            }
            RuntimeEvent::Log(line) => {
                self.main.append_log(&line);
                return;
            }
            RuntimeEvent::Error(message) => {
                self.main.on_error(&capitalize(&message));
                self.last_error = Some(message);
            }
            RuntimeEvent::Stopped => {
                self.listen = None;
            }
        }
        self.refresh_status();
    }

    /// The tray menu's choice.
    fn on_menu(&mut self, command: u32) {
        match command {
            tray::cmd::OPEN => show_later(None),
            tray::cmd::PAIR => show_later(Some(Page::Pair)),
            tray::cmd::SEND => show_later(Some(Page::Send)),
            tray::cmd::SECRETS => show_later(Some(Page::Secrets)),
            tray::cmd::SETTINGS => show_later(Some(Page::Settings)),
            tray::cmd::LOGS => show_later(Some(Page::Logs)),
            tray::cmd::USB => {
                let on = !self.config.adb_enabled;
                self.config.adb_enabled = on;
                self.send(RuntimeCommand::SetAdbEnabled(on));
                self.persist_config();
                self.main.sync_toggles(on, self.autostart);
                self.refresh_status();
            }
            tray::cmd::PAUSE => self.set_paused(!self.paused),
            tray::cmd::AUTOSTART => {
                let on = !self.autostart;
                self.set_autostart(on);
                self.refresh_status();
            }
            tray::cmd::CONFIG => {
                if let Some(folder) = self.config_path.parent() {
                    win::open_path(folder);
                }
            }
            tray::cmd::EXIT => defer(exit_app),
            _ => {}
        }
    }

    fn set_paused(&mut self, paused: bool) {
        self.config.paused = paused;
        self.send(RuntimeCommand::SetPaused(paused));
        self.persist_config();
    }

    fn menu_state(&self) -> tray::MenuState {
        tray::MenuState {
            usb: self.config.adb_enabled,
            phone_connected: self.connected_phones() > 0,
            paused: self.paused,
            autostart: self.autostart,
        }
    }

    /// Settings → Save: validate, write the file, reload the runtime (or start it).
    fn save_settings(&mut self) {
        let values = self.main.settings_values();
        let config = match forms::apply_form(&self.config, &values) {
            Ok(config) => config,
            Err(error) => {
                self.main.set_settings_message(&capitalize(&error));
                return;
            }
        };
        if let Err(error) = config::save_config(&self.config_path, &config) {
            self.main.set_settings_message(&capitalize(&error));
            return;
        }
        let want_autostart = self.main.ui.get_set_autostart();
        if want_autostart != self.autostart {
            self.set_autostart(want_autostart);
        }
        self.config = config.clone();
        let message = if self.runtime.0.is_some() {
            self.runtime.send(RuntimeCommand::Reload(config));
            "Saved. The helper is restarting with the new settings.".to_string()
        } else {
            self.start_runtime(config)
        };
        self.main.set_settings_message(&message);
        self.refresh_status();
    }

    /// Starts the runtime after a failed start (for example a busy port fixed in Settings).
    fn start_runtime(&mut self, config: Config) -> String {
        let (sender, events) = channel::<RuntimeEvent>();
        let wake = Arc::clone(&self.pending);
        let target = self.msg_hwnd.0 as isize;
        match runtime::start(config, move |event| {
            let _ = sender.send(event);
            if !wake.swap(true, Ordering::AcqRel) {
                win::post_raw(target, WM_RUNTIME, 0, 0);
            }
        }) {
            Ok(handle) => {
                self.events = events;
                self.runtime = Runtime(Some(handle));
                self.last_error = None;
                "Saved. The helper started.".to_string()
            }
            Err(error) => format!(
                "Saved, but the helper did not start: {}",
                capitalize(error.message())
            ),
        }
    }
}

/// Window procedure of the hidden message window (tray icon, runtime wake-ups, second launch).
unsafe extern "system" fn message_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let result = handle_message_window(hwnd, msg, wparam.0, lparam.0);
    run_deferred();
    match result {
        Some(result) => LRESULT(result),
        // SAFETY: default handling for messages we do not handle.
        None => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Listens for USB device arrival / removal on the hidden message window, so a phone being
/// plugged in or unplugged is noticed at once instead of on the next adb poll.
fn register_usb_notifications(hwnd: HWND) -> Option<HDEVNOTIFY> {
    let filter = DEV_BROADCAST_DEVICEINTERFACE_W {
        dbcc_size: std::mem::size_of::<DEV_BROADCAST_DEVICEINTERFACE_W>() as u32,
        dbcc_devicetype: DBT_DEVTYP_DEVICEINTERFACE.0,
        dbcc_reserved: 0,
        dbcc_classguid: GUID_DEVINTERFACE_USB_DEVICE,
        dbcc_name: [0],
    };
    // SAFETY: `filter` is a plain-data struct that outlives the call; `hwnd` is a live window.
    match unsafe {
        RegisterDeviceNotificationW(
            HANDLE(hwnd.0),
            std::ptr::from_ref(&filter).cast(),
            DEVICE_NOTIFY_WINDOW_HANDLE,
        )
    } {
        Ok(handle) => Some(handle),
        Err(error) => {
            tracing::warn!("could not listen for USB device changes: {error}");
            None
        }
    }
}

fn handle_message_window(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> Option<isize> {
    match msg {
        WM_DEVICECHANGE => {
            let event = wparam as u32;
            if event == DBT_DEVICEARRIVAL || event == DBT_DEVICEREMOVECOMPLETE {
                let arrived = event == DBT_DEVICEARRIVAL;
                tracing::debug!(
                    arrived,
                    "USB device changed; refreshing adb and paired phones"
                );
                with_app(|app| app.send(RuntimeCommand::RefreshAdb));
            }
            Some(1)
        }
        WM_TRAY => {
            let event = (lparam & 0xffff) as u32;
            match event {
                WM_CONTEXTMENU => {
                    let at = POINT {
                        x: i32::from((wparam & 0xffff) as u16 as i16),
                        y: i32::from(((wparam >> 16) & 0xffff) as u16 as i16),
                    };
                    defer(move || {
                        let Some((owner, state)) = with_app(|app| (app.msg_hwnd, app.menu_state()))
                        else {
                            return;
                        };
                        let command = tray::show_menu(owner, at, state);
                        with_app(|app| app.on_menu(command));
                    });
                }
                WM_LBUTTONUP => show_later(None),
                // NIN_KEYSELECT: Enter / Space on the focused icon.
                0x0401 => show_later(None),
                _ => {}
            }
            Some(0)
        }
        WM_SHOW => {
            show_later(None);
            Some(0)
        }
        WM_RUNTIME => {
            if with_app(App::drain_events).is_none() {
                // Busy right now: try again shortly (the events stay queued).
                win::set_timer(hwnd, TIMER_DRAIN, 100);
            }
            Some(0)
        }
        WM_TIMER if wparam == TIMER_DRAIN => {
            win::kill_timer(hwnd, TIMER_DRAIN);
            if with_app(App::drain_events).is_none() {
                win::set_timer(hwnd, TIMER_DRAIN, 100);
            }
            Some(0)
        }
        WM_HELLO => {
            with_app(|app| app.main.on_consent());
            Some(0)
        }
        WM_CLOSE => {
            defer(exit_app);
            Some(0)
        }
        WM_QUERYENDSESSION => {
            adb::set_session_ending(true);
            Some(1)
        }
        WM_ENDSESSION => {
            // Zero means the shutdown was cancelled.
            adb::set_session_ending(wparam != 0);
            if wparam != 0 {
                defer(exit_app);
            }
            Some(0)
        }
        _ => {
            let taskbar = with_app(|app| app.taskbar_created);
            if taskbar.is_some_and(|id| id != 0 && id == msg) {
                // Explorer restarted: the icon is gone, add it again.
                with_app(App::add_tray_icon);
                return Some(0);
            }
            None
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn no_adb_is_started_while_windows_shuts_down() {
        let tokio = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        // cmd stands in for adb: it always starts and succeeds.
        let runs = || {
            tokio
                .block_on(adb::run_adb("cmd", &["/C", "echo ok"]))
                .is_some()
        };
        assert!(runs());
        // Windows asks whether it may shut down.
        let answer = handle_message_window(HWND::default(), WM_QUERYENDSESSION, 0, 0);
        assert_eq!(answer, Some(1));
        assert!(!runs());
        // Another program cancelled the shutdown.
        handle_message_window(HWND::default(), WM_ENDSESSION, 0, 0);
        assert!(runs());
    }
}
