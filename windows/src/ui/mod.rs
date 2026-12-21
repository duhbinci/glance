//! The tray app: single instance, notification icon, main window, and the runtime plumbing.
//!
//! **Threads.** Everything here runs on the UI thread. The runtime's event callback (on runtime
//! threads) only pushes onto an mpsc channel and posts `WM_RUNTIME` to the hidden message window;
//! the UI thread drains the channel.
//!
//! **State.** The app state lives in a thread-local `RefCell`. Window procedures borrow it with
//! `try_borrow_mut`, so a message that arrives while a handler is running (Win32 sends some
//! messages synchronously) falls back to the default handling instead of panicking. Anything
//! modal (message boxes, the tray menu, the Open dialog) or anything that re-enters the window
//! procedure in a way that matters is queued with [`defer`] and run once the borrow is released.

#![allow(unsafe_code)]

mod controls;
mod devices;
mod icon;
mod listview;
mod logs;
mod main_window;
mod pair;
mod qr;
mod send_secret;
mod settings;
mod stored_secrets;
mod theme;
mod tray;
mod win;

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
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, FillRect, HDC, PAINTSTRUCT};
use windows::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AllocConsole, AttachConsole, GetStdHandle, STD_ERROR_HANDLE,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Controls::{
    ICC_BAR_CLASSES, ICC_LISTVIEW_CLASSES, ICC_STANDARD_CLASSES, ICC_TAB_CLASSES,
    INITCOMMONCONTROLSEX, InitCommonControlsEx,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, DBT_DEVICEARRIVAL, DBT_DEVICEREMOVECOMPLETE,
    DBT_DEVTYP_DEVICEINTERFACE, DEV_BROADCAST_DEVICEINTERFACE_W, DEVICE_NOTIFY_WINDOW_HANDLE,
    DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW, GetMessageW, GetSystemMetrics,
    HDEVNOTIFY, IDC_ARROW, IsDialogMessageW, IsIconic, LoadCursorW, MINMAXINFO, MSG,
    PostQuitMessage, RegisterClassExW, RegisterDeviceNotificationW, RegisterWindowMessageW,
    SM_CXICON, SM_CXSMICON, SW_RESTORE, SetForegroundWindow, ShowWindow, TranslateMessage,
    UnregisterDeviceNotification, WM_APP, WM_CLOSE, WM_COMMAND, WM_CONTEXTMENU, WM_CTLCOLORBTN,
    WM_CTLCOLOREDIT, WM_CTLCOLORLISTBOX, WM_CTLCOLORSTATIC, WM_DEVICECHANGE, WM_DPICHANGED,
    WM_ENDSESSION, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_LBUTTONDBLCLK, WM_NOTIFY, WM_PAINT,
    WM_QUERYENDSESSION, WM_SIZE, WM_TIMER, WNDCLASSEXW,
};
use windows::core::{PCWSTR, w};

use crate::config::{self, Config};
use crate::runtime::{self, RuntimeCommand, RuntimeEvent, RuntimeHandle};
use crate::{autostart, logbuf};
use icon::Icon;
use main_window::{MainWindow, Tab};
use win::Rect;

/// Notification-icon callback.
const WM_TRAY: u32 = WM_APP + 1;
/// "Show the main window" (posted by a second launch).
const WM_SHOW: u32 = WM_APP + 2;
/// Runtime events are waiting in the channel.
const WM_RUNTIME: u32 = WM_APP + 3;
/// Lay the main window out again (a WM_SIZE arrived while the state was busy).
const WM_RELAYOUT: u32 = WM_APP + 4;
/// Windows Hello verification finished; the secrets page shows the result.
const WM_HELLO: u32 = WM_APP + 5;

const MESSAGE_CLASS: &str = "GlanceHelper.MessageWindow";
const MUTEX_NAME: PCWSTR = w!("Local\\GlanceHelper.SingleInstance");
const TIMER_DRAIN: usize = 41;
const SHUTDOWN_LIMIT: Duration = Duration::from_secs(10);
const IDCANCEL: u16 = 2;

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
    _window_icons: (Icon, Icon),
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

/// Asks for another layout pass when the state is busy (not when it does not exist yet or any
/// more, which would only spin).
fn relayout_later(hwnd: HWND) {
    let busy = APP.with(|cell| cell.try_borrow_mut().is_err());
    if busy {
        win::post(hwnd, WM_RELAYOUT, 0, 0);
    }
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
    init_common_controls();
    let theme = theme::init();

    let (config, config_path, config_error) = match load_config() {
        Ok(loaded) => loaded,
        Err(message) => {
            win::error_box(None, &message);
            return ExitCode::FAILURE;
        }
    };

    let small = system_metric(SM_CXSMICON, 16);
    let large = system_metric(SM_CXICON, 32);
    let window_icons = (Icon::new(large), Icon::new(small));
    if !register_classes(&window_icons) {
        win::error_box(None, "Could not register the Glance Helper windows.");
        return ExitCode::FAILURE;
    }
    let msg_hwnd = win::create(
        0,
        MESSAGE_CLASS,
        "Glance Helper",
        0,
        Rect::default(),
        None,
        0,
    );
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

    let Some(main) = MainWindow::create(theme, config.data_dir.clone()) else {
        win::error_box(None, "Could not create the Glance Helper window.");
        if let Some(handle) = handle {
            handle.shutdown(SHUTDOWN_LIMIT);
        }
        destroy(msg_hwnd);
        return ExitCode::FAILURE;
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
        _window_icons: window_icons,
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
        app.main.logs.reload();
        app.main
            .settings
            .load(&app.config, app.autostart, &app.config_path);
        app.refresh_status();
    });

    if let Some(message) = config_error.or(start_error) {
        defer(move || {
            show_main(Some(Tab::Settings));
            with_app(|app| app.main.settings.set_message(&capitalize(&message)));
            let owner = with_app(|app| app.main.hwnd);
            win::error_box(
                owner,
                &format!(
                    "Glance Helper could not start sharing:\n\n{}",
                    capitalize(&message)
                ),
            );
        });
        run_deferred();
    }

    message_loop();

    APP.with(|cell| cell.borrow_mut().take());
    drop(instance);
    tracing::info!("glance-helper stopped");
    ExitCode::SUCCESS
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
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

fn init_common_controls() {
    let init = INITCOMMONCONTROLSEX {
        dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_LISTVIEW_CLASSES | ICC_TAB_CLASSES | ICC_STANDARD_CLASSES | ICC_BAR_CLASSES,
    };
    // SAFETY: the struct is initialised with its size.
    let _ = unsafe { InitCommonControlsEx(&init) };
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

fn register_classes(icons: &(Icon, Icon)) -> bool {
    let message = win::wide(MESSAGE_CLASS);
    let main = win::wide(main_window::MAIN_CLASS);
    // SAFETY: the class names outlive the calls (Win32 copies them); the icons live in the app
    // state until the windows are gone; the window procedures are `extern "system"` functions.
    unsafe {
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        let message_class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(message_proc),
            hInstance: win::instance(),
            lpszClassName: PCWSTR(message.as_ptr()),
            hIcon: icons.0.0,
            hIconSm: icons.1.0,
            ..Default::default()
        };
        let main_class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(main_proc),
            hInstance: win::instance(),
            lpszClassName: PCWSTR(main.as_ptr()),
            hCursor: cursor,
            hIcon: icons.0.0,
            hIconSm: icons.1.0,
            ..Default::default()
        };
        RegisterClassExW(&message_class) != 0 && RegisterClassExW(&main_class) != 0
    }
}

fn destroy(hwnd: HWND) {
    // SAFETY: a window created on this thread.
    let _ = unsafe { DestroyWindow(hwnd) };
}

fn message_loop() {
    let mut msg = MSG::default();
    // SAFETY: the standard message loop over a MSG on the stack. IsDialogMessageW gives the main
    // window Tab / Shift+Tab navigation between controls.
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let main = with_app(|app| app.main.hwnd);
            if let Some(main) = main
                && win::is_visible(main)
                && IsDialogMessageW(main, &msg).as_bool()
            {
                run_deferred();
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Shows the main window, optionally on a tab, and brings it to the front.
fn show_main(tab: Option<Tab>) {
    let Some(hwnd) = with_app(|app| {
        app.main.center_once();
        if let Some(tab) = tab {
            app.main.select(tab);
        }
        app.main.hwnd
    }) else {
        return;
    };
    // SAFETY: plain calls on our own window.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        } else {
            win::show(hwnd, true);
        }
        let _ = SetForegroundWindow(hwnd);
    }
    with_app(|app| {
        app.main.layout();
        if tab == Some(Tab::Send) {
            app.main.send.focus_value();
        }
    });
}

/// Stops the runtime, removes the icon and ends the message loop.
fn exit_app() {
    let Some((handle, msg_hwnd, main_hwnd, usb_notify)) = with_app(|app| {
        (
            app.runtime.0.take(),
            app.msg_hwnd,
            app.main.hwnd,
            app.usb_notify.take(),
        )
    }) else {
        return;
    };
    if let Some(notify) = usb_notify {
        // SAFETY: the handle came from RegisterDeviceNotificationW and is unregistered once.
        unsafe {
            let _ = UnregisterDeviceNotification(notify);
        }
    }
    win::show(main_hwnd, false);
    if let Some(handle) = handle {
        if handle.shutdown(SHUTDOWN_LIMIT) {
            tracing::info!("runtime stopped");
        } else {
            tracing::warn!("runtime did not stop within {}s", SHUTDOWN_LIMIT.as_secs());
        }
    }
    tray::remove(msg_hwnd);
    tracing::info!("tray icon removed");
    destroy(main_hwnd);
    destroy(msg_hwnd);
    // SAFETY: plain call; ends GetMessageW's loop.
    unsafe { PostQuitMessage(0) };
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
        let text = main_window::status_text(
            self.listen,
            self.paused,
            self.config.adb_enabled,
            &self.adb_devices,
            self.adb_error.as_deref(),
            self.last_error.as_deref(),
        );
        self.main.set_status(&text);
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
            .settings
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
                    .pair
                    .on_pairing(&code, &address, expires_at, &qr_payload);
                return;
            }
            RuntimeEvent::PairingDone { device } => {
                self.main.pair.on_done(&device.name);
                return;
            }
            RuntimeEvent::PairingCancelled => {
                self.main.pair.on_cancelled();
                return;
            }
            RuntimeEvent::Devices(devices) => {
                self.main.devices.set_devices(&devices);
                self.main.send.set_devices(&devices);
                self.devices = devices;
            }
            RuntimeEvent::AdbState { devices, error } => {
                self.adb_devices = devices;
                self.adb_error = error;
            }
            RuntimeEvent::SecretResult { results, error } => {
                self.main.send.on_result(&results, error.as_deref());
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
                self.main.logs.append(&line);
                return;
            }
            RuntimeEvent::Error(message) => {
                self.main.pair.on_error(&capitalize(&message));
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
            tray::cmd::OPEN => defer(|| show_main(None)),
            tray::cmd::PAIR => defer(|| show_main(Some(Tab::Pair))),
            tray::cmd::SEND => defer(|| show_main(Some(Tab::Send))),
            tray::cmd::SECRETS => defer(|| show_main(Some(Tab::Secrets))),
            tray::cmd::SETTINGS => defer(|| show_main(Some(Tab::Settings))),
            tray::cmd::LOGS => defer(|| show_main(Some(Tab::Logs))),
            tray::cmd::USB => {
                let on = !self.config.adb_enabled;
                self.config.adb_enabled = on;
                self.send(RuntimeCommand::SetAdbEnabled(on));
                self.persist_config();
                self.main.settings.sync_toggles(on, self.autostart);
                self.refresh_status();
            }
            tray::cmd::PAUSE => {
                let paused = !self.paused;
                self.config.paused = paused;
                self.send(RuntimeCommand::SetPaused(paused));
                self.persist_config();
            }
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
        let values = self.main.settings.values();
        let config = match settings::apply_form(&self.config, &values) {
            Ok(config) => config,
            Err(error) => {
                self.main.settings.set_message(&capitalize(&error));
                return;
            }
        };
        if let Err(error) = config::save_config(&self.config_path, &config) {
            self.main.settings.set_message(&capitalize(&error));
            return;
        }
        let want_autostart = self.main.settings.autostart_checked();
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
        self.main.settings.set_message(&message);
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

    /// WM_COMMAND on the main window.
    fn on_main_command(&mut self, id: u16, code: u32) {
        if id == IDCANCEL {
            // Escape (through IsDialogMessage) hides the window, like closing it.
            win::show(self.main.hwnd, false);
            return;
        }
        let mut save = false;
        let mut status = None;
        let handled = self.main.devices.on_command(id)
            || self.main.pair.on_command(id, &self.runtime)
            || self.main.send.on_command(id, code, &self.runtime)
            || self.main.secrets.on_command(id, self.main.hwnd)
            || self.main.settings.on_command(id, &mut save)
            || self.main.logs.on_command(id, &mut status);
        if !handled {
            return;
        }
        if save {
            self.save_settings();
        }
        if let Some(status) = status {
            self.main.set_status(&status);
        }
    }

    /// WM_NOTIFY on the main window.
    fn on_main_notify(&mut self, lparam: isize) -> Option<isize> {
        let header = listview::notify_header(lparam)?;
        let code = header.code as i32;
        if self.main.is_tabs(header.hwndFrom) && code == main_window::TCN_SELCHANGE {
            self.last_error = None;
            self.main.tab_clicked();
            self.refresh_status();
            return Some(0);
        }
        if header.idFrom == usize::from(devices::ID_LIST) {
            return self.main.devices.on_notify(code, lparam, &self.runtime);
        }
        None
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
                WM_LBUTTONDBLCLK => defer(|| show_main(None)),
                // NIN_KEYSELECT: Enter / Space on the focused icon.
                0x0401 => defer(|| show_main(None)),
                _ => {}
            }
            Some(0)
        }
        WM_SHOW => {
            defer(|| show_main(None));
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
        WM_CLOSE => {
            defer(exit_app);
            Some(0)
        }
        WM_QUERYENDSESSION => Some(1),
        WM_ENDSESSION => {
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

/// Window procedure of the main window.
unsafe extern "system" fn main_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let result = handle_main_window(hwnd, msg, wparam.0, lparam.0);
    run_deferred();
    match result {
        Some(result) => LRESULT(result),
        // SAFETY: default handling for messages we do not handle.
        None => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn handle_main_window(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> Option<isize> {
    match msg {
        WM_CLOSE => {
            win::show(hwnd, false);
            Some(0)
        }
        WM_SIZE | WM_RELAYOUT => {
            if with_app(|app| app.main.layout()).is_none() {
                relayout_later(hwnd);
            }
            Some(0)
        }
        WM_DPICHANGED => {
            let dpi = (wparam & 0xffff) as u32;
            if lparam != 0 {
                // SAFETY: for WM_DPICHANGED the lparam points to the suggested window RECT,
                // valid during the message.
                let suggested = unsafe { *(lparam as *const windows::Win32::Foundation::RECT) };
                win::place(hwnd, Rect::from_win(suggested));
            }
            if with_app(|app| app.main.dpi_changed(dpi)).is_none() {
                relayout_later(hwnd);
            }
            Some(0)
        }
        WM_GETMINMAXINFO => {
            if lparam != 0
                && let Some((w, h)) = with_app(|app| app.main.min_size())
            {
                // SAFETY: for WM_GETMINMAXINFO the lparam points to a writable MINMAXINFO.
                let info = unsafe { &mut *(lparam as *mut MINMAXINFO) };
                info.ptMinTrackSize.x = w;
                info.ptMinTrackSize.y = h;
            }
            Some(0)
        }
        WM_COMMAND => {
            let id = (wparam & 0xffff) as u16;
            let code = ((wparam >> 16) & 0xffff) as u32;
            with_app(|app| app.on_main_command(id, code));
            Some(0)
        }
        WM_NOTIFY => with_app(|app| app.on_main_notify(lparam)).flatten(),
        WM_TIMER if wparam == pair::TIMER_COUNTDOWN => {
            with_app(|app| app.main.pair.tick());
            Some(0)
        }
        WM_HELLO => {
            with_app(|app| app.main.secrets.on_consent_done());
            Some(0)
        }
        WM_ERASEBKGND => {
            let theme = theme::current();
            let rect = win::client_rect(hwnd).to_win();
            // SAFETY: the DC comes with WM_ERASEBKGND and is valid during it.
            unsafe {
                FillRect(
                    HDC(wparam as *mut core::ffi::c_void),
                    &rect,
                    theme.background_brush,
                )
            };
            Some(1)
        }
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            // SAFETY: BeginPaint/EndPaint pair on our own window with a PAINTSTRUCT on the stack.
            unsafe {
                let hdc = BeginPaint(hwnd, &mut paint);
                pair::paint(hdc);
                let _ = EndPaint(hwnd, &paint);
            }
            Some(0)
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
            let child = HWND(lparam as *mut core::ffi::c_void);
            // SAFETY: plain query on the control that asked.
            let id = unsafe { windows::Win32::UI::WindowsAndMessaging::GetDlgCtrlID(child) };
            let muted = u16::try_from(id).is_ok_and(|id| id >= controls::HINT_ID_BASE);
            Some(theme::ctl_color_static(wparam, muted).0)
        }
        WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            theme::ctl_color_field(wparam).map(|result| result.0)
        }
        _ => None,
    }
}
