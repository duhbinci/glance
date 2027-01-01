//! The helper as an embeddable runtime for the tray UI (and the legacy CLI `run`).
//!
//! [`start`] spawns one thread that owns a multi-threaded tokio runtime. On it run the helper
//! server with the media, system and usage modules, the `adb reverse` loop and the local control
//! channel (so `glance-helper pair`/`devices`/`status` keep working against a running tray).
//! The UI drives it with [`RuntimeCommand`]s through [`RuntimeHandle::send`] and learns what
//! happened from [`RuntimeEvent`]s delivered to the callback given to [`start`].
//!
//! **Event callback rules.** It is called from runtime threads, so it must return quickly and
//! never block (post a window message and return). It must not call back into
//! [`RuntimeHandle`] methods that wait (`shutdown`). `RuntimeEvent::Pairing` carries the
//! one-time pairing code; do not log events wholesale.
//!
//! Secret values travel only inside [`RuntimeCommand::SendSecret`] as `Zeroizing<String>`; they
//! are never logged and the `Debug` output of a command redacts them.

// The tray UI is the caller; until it lands parts of this are only used by tests.
#![allow(dead_code)]

use std::collections::HashMap;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use glance_helper_core::modules::{
    AiActivityConfig, AiActivityModule, ClaudeUsageConfig, ClaudeUsageModule, CodexUsageConfig,
    CodexUsageModule, GithubConfig, GithubModule, MediaModule, OpencodeUsageConfig,
    OpencodeUsageModule, WindowsSystemModule,
};
use glance_helper_core::{
    Helper, HelperConfig, HelperHandle, Module, PairingHandle, PairingOutcome, ProvisionStatus,
};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinSet;
use zeroize::Zeroizing;

use super::logbuf;
use crate::config::{Config, valid_name, validate};
use crate::control::{RunState, control_path, new_token, serve_control, write_control_info};
pub use crate::provision::DeviceInfo;
use crate::provision::list_devices;
pub use glance_protocol::{Ident, Permissions, ProvisionKind};

/// How often the runtime re-reads the paired phones to notice connect/disconnect changes.
const DEVICE_POLL: Duration = Duration::from_secs(2);
const TASK_STOP_LIMIT: Duration = Duration::from_secs(5);
const HELPER_STOP_LIMIT: Duration = Duration::from_secs(4);
const ALIASES_FILE: &str = "aliases.json";

/// Why the runtime could not start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    message: String,
}

impl Error {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// Human-readable text (never contains secret values).
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// What the UI asks the runtime to do. Sent with [`RuntimeHandle::send`]; none of them block.
/// Failures come back as [`RuntimeEvent::Error`].
pub enum RuntimeCommand {
    /// Open a one-time pairing code (replaces any open code). Answered by
    /// [`RuntimeEvent::Pairing`], then one of `PairingDone` / `PairingCancelled`. The phone always
    /// gets `view`; the booleans add more. Needs sharing not paused.
    OpenPairing {
        /// Also allow media control (play/pause, volume).
        allow_media: bool,
        /// Also allow actions the helper offers.
        allow_actions: bool,
        /// Also allow this PC to push secrets to the phone.
        allow_provision: bool,
    },
    /// Close the open pairing code. Answered by [`RuntimeEvent::PairingCancelled`].
    CancelPairing,
    /// Unpair a phone and drop its connections. Answered by a fresh `Devices` event.
    Revoke(Ident),
    /// Give a phone a local display name (kept in `aliases.json` in the data folder; the phone's
    /// own name is untouched). An empty name removes the alias. Answered by a fresh `Devices`.
    Rename(Ident, String),
    /// Push a secret to one phone (`device`) or every paired phone (`None`). The phone asks its
    /// user first, so this can take up to two minutes. Answered by [`RuntimeEvent::SecretResult`].
    SendSecret {
        /// What the value is.
        kind: ProvisionKind,
        /// Optional label shown on the phone (e.g. an account name).
        name: Option<String>,
        /// The secret (1 to 8192 bytes). Wiped from memory once sent.
        value: Zeroizing<String>,
        /// Replace an existing value of the same kind and name.
        replace: bool,
        /// Target phone, or `None` for all.
        device: Option<Ident>,
    },
    /// Pause (`true`) stops the helper server, control channel and adb loop; resume (`false`)
    /// starts them again. Answered by [`RuntimeEvent::Paused`] (and `Started` on resume).
    SetPaused(bool),
    /// Turn the `adb reverse` loop on or off while running. Answered by `AdbState`.
    SetAdbEnabled(bool),
    /// A USB device appeared or went away: poll adb now and re-read the paired phones. Answered
    /// by `AdbState` / `Devices` when something changed.
    RefreshAdb,
    /// Apply a new config: stops the helper and adb loop and starts them again with it
    /// (respecting `paused`). The data folder cannot change while running; a different
    /// `data_dir` is ignored. The caller saves the config file itself (`config::save_config`).
    Reload(Config),
    /// Stop everything and end the runtime thread. Ends with [`RuntimeEvent::Stopped`].
    Shutdown,
}

impl fmt::Debug for RuntimeCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OpenPairing {
                allow_media,
                allow_actions,
                allow_provision,
            } => f
                .debug_struct("OpenPairing")
                .field("allow_media", allow_media)
                .field("allow_actions", allow_actions)
                .field("allow_provision", allow_provision)
                .finish(),
            Self::CancelPairing => f.write_str("CancelPairing"),
            Self::Revoke(id) => f.debug_tuple("Revoke").field(id).finish(),
            Self::Rename(id, name) => f.debug_tuple("Rename").field(id).field(name).finish(),
            Self::SendSecret {
                kind,
                name,
                replace,
                device,
                ..
            } => f
                .debug_struct("SendSecret")
                .field("kind", &kind.label())
                .field("name", name)
                .field("value", &"<redacted>")
                .field("replace", replace)
                .field("device", device)
                .finish(),
            Self::SetPaused(paused) => f.debug_tuple("SetPaused").field(paused).finish(),
            Self::SetAdbEnabled(on) => f.debug_tuple("SetAdbEnabled").field(on).finish(),
            Self::RefreshAdb => f.write_str("RefreshAdb"),
            Self::Reload(config) => f.debug_tuple("Reload").field(config).finish(),
            Self::Shutdown => f.write_str("Shutdown"),
        }
    }
}

/// How one phone answered a [`RuntimeCommand::SendSecret`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecretStatus {
    /// The phone stored the value.
    Stored,
    /// The phone refused or failed (short reason from the phone, never the value).
    Rejected(String),
    /// The phone was not paired with the provision permission; nothing was sent.
    NotPermitted,
    /// The phone is not connected right now; nothing was sent.
    NotConnected,
    /// The phone did not answer in time.
    NoAnswer,
}

/// Result for one phone in [`RuntimeEvent::SecretResult`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecretOutcome {
    /// Phone id.
    pub device_id: Ident,
    /// Phone name (with the local alias applied).
    pub device_name: String,
    /// What happened.
    pub status: SecretStatus,
}

/// What the runtime tells the UI. Delivered to the callback passed to [`start`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeEvent {
    /// The helper is listening (sent after `start` and after each resume or reload).
    Started {
        /// The loopback address and port (USB phones reach it through `adb reverse`).
        listen: SocketAddr,
    },
    /// A pairing code is open. Show the QR (`qr_payload`) and the typed details.
    Pairing {
        /// Code as `XXXX-XXXX-XXXX`.
        code: String,
        /// Address the phone connects to (first advertised address).
        address: String,
        /// When the code expires, Unix milliseconds. Use it for the countdown.
        expires_at: u64,
        /// Text to encode in the QR (a `glance://` URI).
        qr_payload: String,
    },
    /// A phone paired with the open code. A `Devices` event follows.
    PairingDone {
        /// The phone that paired.
        device: DeviceInfo,
    },
    /// The open code ended without a pairing: cancelled, expired, or sharing was paused. Not sent
    /// when a newer code replaced it (that one sends its own `Pairing`).
    PairingCancelled,
    /// Paired phones with their grants and connection state. Sent on start, after changes, and
    /// whenever a phone connects or disconnects. Not sent while paused (keep the last list).
    Devices(Vec<DeviceInfo>),
    /// `adb reverse` state, sent when it changes (and with an empty list when the loop stops).
    AdbState {
        /// Ready USB phones as `(serial, reversed)`; `reversed` means the phone can reach us.
        devices: Vec<(String, bool)>,
        /// Why adb is not usable (not installed, not on PATH), or `None`.
        error: Option<String>,
    },
    /// The answer to a `SendSecret`: one entry per targeted phone, or `error` when nothing was
    /// sent (no phones, unknown phone, invalid value). The value is never included.
    SecretResult {
        /// Per-phone results (empty when `error` is set).
        results: Vec<SecretOutcome>,
        /// Failure before anything was sent.
        error: Option<String>,
    },
    /// Sharing was paused (`true`) or resumed (`false`).
    Paused(bool),
    /// One formatted log line (same text as the Logs tab ring buffer in `logbuf`).
    Log(String),
    /// A command failed; a short message for a status bar or balloon. Never holds secrets.
    Error(String),
    /// The runtime has stopped; the last event.
    Stopped,
}

type Events = Arc<dyn Fn(RuntimeEvent) + Send + Sync>;

enum Internal {
    RefreshDevices,
}

/// Controls a running runtime. Dropping it asks the runtime to stop (without waiting).
pub struct RuntimeHandle {
    commands: mpsc::UnboundedSender<RuntimeCommand>,
    thread: Option<JoinHandle<()>>,
    finished: std::sync::mpsc::Receiver<()>,
}

impl RuntimeHandle {
    /// Queues a command. Returns false when the runtime has already stopped.
    pub fn send(&self, command: RuntimeCommand) -> bool {
        self.commands.send(command).is_ok()
    }

    /// Asks the runtime to stop and waits up to `timeout` for its thread to end. Returns true
    /// when it ended in time (the thread is then joined); false when it was left behind.
    pub fn shutdown(mut self, timeout: Duration) -> bool {
        let _ = self.commands.send(RuntimeCommand::Shutdown);
        let ended = matches!(
            self.finished.recv_timeout(timeout),
            Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        );
        if ended && let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        ended
    }
}

impl Drop for RuntimeHandle {
    fn drop(&mut self) {
        let _ = self.commands.send(RuntimeCommand::Shutdown);
    }
}

/// Starts the runtime on its own thread and returns once it is up (or failed to come up).
///
/// This blocks the caller briefly (opening the data folder, binding the port). It fails when the
/// config is invalid, another helper already uses the data folder, or the port cannot be bound.
/// Once it is up, the log buffer ([`logbuf::global`]) forwards each new line as
/// [`RuntimeEvent::Log`] until the runtime stops; call `logbuf::init` first so a subscriber
/// feeds it (the buffer itself always holds the last 2000 lines for the Logs tab).
pub fn start(
    config: Config,
    events: impl Fn(RuntimeEvent) + Send + Sync + 'static,
) -> Result<RuntimeHandle, Error> {
    validate(&config).map_err(Error::new)?;
    let events: Events = Arc::new(events);
    let (commands, receiver) = mpsc::unbounded_channel();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
    let (finished_tx, finished_rx) = std::sync::mpsc::channel::<()>();

    let thread_events = Arc::clone(&events);
    let spawned = std::thread::Builder::new()
        .name("glance-runtime".to_string())
        .spawn(move || {
            match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("glance-worker")
                .enable_all()
                .build()
            {
                Ok(runtime) => {
                    runtime.block_on(run(config, receiver, thread_events, ready_tx));
                    runtime.shutdown_timeout(Duration::from_secs(2));
                }
                Err(_) => {
                    let _ = ready_tx.send(Err("could not start the async runtime".to_string()));
                }
            }
            let _ = finished_tx.send(());
        });
    let thread = match spawned {
        Ok(thread) => thread,
        Err(_) => return Err(Error::new("could not start the runtime thread")),
    };
    match ready_rx.recv() {
        Ok(Ok(())) => {
            let log_events = Arc::clone(&events);
            logbuf::global().set_forward(Some(Arc::new(move |line| {
                log_events(RuntimeEvent::Log(line));
            })));
            Ok(RuntimeHandle {
                commands,
                thread: Some(thread),
                finished: finished_rx,
            })
        }
        Ok(Err(message)) => {
            let _ = thread.join();
            Err(Error::new(message))
        }
        Err(_) => {
            let _ = thread.join();
            Err(Error::new("the runtime stopped while starting"))
        }
    }
}

/// Everything that exists while sharing is not paused.
struct Running {
    helper: Arc<HelperHandle>,
    control_shutdown: watch::Sender<bool>,
    control_task: tokio::task::JoinHandle<()>,
}

struct AdbTask {
    shutdown: watch::Sender<bool>,
    wake: watch::Sender<u64>,
    task: tokio::task::JoinHandle<()>,
}

struct PairingTask {
    cancel: oneshot::Sender<()>,
    task: tokio::task::JoinHandle<()>,
}

struct Service {
    config: Config,
    events: Events,
    internal: mpsc::UnboundedSender<Internal>,
    lock: Option<File>,
    running: Option<Running>,
    adb: Option<AdbTask>,
    pairing: Option<PairingTask>,
    secrets: JoinSet<()>,
    aliases: Arc<HashMap<String, String>>,
    last_devices: Option<Vec<DeviceInfo>>,
}

async fn run(
    config: Config,
    mut commands: mpsc::UnboundedReceiver<RuntimeCommand>,
    events: Events,
    ready: std::sync::mpsc::Sender<Result<(), String>>,
) {
    let (internal_tx, mut internal_rx) = mpsc::unbounded_channel();
    let mut service = Service {
        aliases: Arc::new(load_aliases(&config.data_dir)),
        config,
        events: Arc::clone(&events),
        internal: internal_tx,
        lock: None,
        running: None,
        adb: None,
        pairing: None,
        secrets: JoinSet::new(),
        last_devices: None,
    };
    if let Err(message) = service.first_start().await {
        let _ = ready.send(Err(message));
        return;
    }
    let _ = ready.send(Ok(()));

    let mut tick = tokio::time::interval(DEVICE_POLL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            command = commands.recv() => match command {
                None | Some(RuntimeCommand::Shutdown) => break,
                Some(command) => service.handle(command).await,
            },
            Some(Internal::RefreshDevices) = internal_rx.recv() => service.refresh_devices(),
            _ = tick.tick() => service.refresh_devices(),
        }
    }
    service.stop_all().await;
    logbuf::global().set_forward(None);
    (events)(RuntimeEvent::Stopped);
}

impl Service {
    fn emit(&self, event: RuntimeEvent) {
        (self.events)(event);
    }

    fn error(&self, message: impl Into<String>) {
        self.emit(RuntimeEvent::Error(message.into()));
    }

    async fn first_start(&mut self) -> Result<(), String> {
        fs::create_dir_all(&self.config.data_dir).map_err(|_| {
            format!(
                "could not create data folder {}",
                self.config.data_dir.display()
            )
        })?;
        self.lock = Some(acquire_lock(&self.config.data_dir)?);
        if self.config.paused {
            tracing::info!("sharing is paused");
            self.emit(RuntimeEvent::Paused(true));
        } else {
            self.start_helper().await?;
        }
        self.sync_adb().await;
        Ok(())
    }

    /// Starts the helper server and control channel; emits `Started` and the first `Devices`.
    async fn start_helper(&mut self) -> Result<(), String> {
        let listen = SocketAddr::from((Ipv4Addr::LOCALHOST, self.config.port));
        let mut helper_config = HelperConfig::new(
            self.config.data_dir.clone(),
            self.config.name.clone(),
            vec![listen],
        );
        // USB only (contract): never announce on the local network.
        helper_config.announce = false;
        let helper = Helper::start(helper_config, build_modules(&self.config))
            .await
            .map_err(|error| error.to_string())?;

        let control_listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await {
            Ok(listener) => listener,
            Err(_) => {
                helper.shutdown().await;
                return Err("could not open the control port".to_string());
            }
        };
        let token = match new_token() {
            Ok(token) => token,
            Err(error) => {
                helper.shutdown().await;
                return Err(error);
            }
        };
        let control_port = control_listener
            .local_addr()
            .map(|address| address.port())
            .unwrap_or(0);
        let info = crate::control::ControlInfo {
            port: control_port,
            token: token.clone(),
        };
        if let Err(error) = write_control_info(&self.config.data_dir, &info) {
            helper.shutdown().await;
            return Err(error);
        }
        tracing::info!(
            "listening on {} (USB only); run `glance-helper pair` to add a phone",
            loopback_address(self.config.port)
        );

        let helper = Arc::new(helper);
        let (control_shutdown, control_rx) = watch::channel(false);
        let state = Arc::new(RunState {
            helper: Arc::clone(&helper),
            advertise: vec![loopback_address(self.config.port)],
            token,
        });
        let control_task = tokio::spawn(serve_control(control_listener, state, control_rx));
        self.running = Some(Running {
            helper,
            control_shutdown,
            control_task,
        });
        self.last_devices = None;
        self.emit(RuntimeEvent::Started { listen });
        self.refresh_devices();
        Ok(())
    }

    /// Stops pairing, secret sends, adb, control and the helper (not the data folder lock).
    async fn stop_helper(&mut self) {
        let had_pairing = self.pairing.take().map(|p| p.task.abort()).is_some();
        self.secrets.abort_all();
        self.stop_adb().await;
        if let Some(mut running) = self.running.take() {
            let _ = running.control_shutdown.send(true);
            if tokio::time::timeout(TASK_STOP_LIMIT, &mut running.control_task)
                .await
                .is_err()
            {
                running.control_task.abort();
            }
            let _ = tokio::time::timeout(HELPER_STOP_LIMIT, running.helper.shutdown()).await;
            let _ = fs::remove_file(control_path(&self.config.data_dir));
        }
        if had_pairing {
            self.emit(RuntimeEvent::PairingCancelled);
        }
    }

    async fn stop_all(&mut self) {
        self.stop_helper().await;
        self.lock = None;
    }

    async fn stop_adb(&mut self) {
        if let Some(mut adb) = self.adb.take() {
            let _ = adb.shutdown.send(true);
            // When Windows shuts down there is no time to wait for adb; aborting kills it.
            if crate::adb::session_ending()
                || tokio::time::timeout(TASK_STOP_LIMIT, &mut adb.task)
                    .await
                    .is_err()
            {
                adb.task.abort();
            }
            self.emit(RuntimeEvent::AdbState {
                devices: Vec::new(),
                error: None,
            });
        }
    }

    /// Makes the adb loop match "helper running and adb enabled".
    async fn sync_adb(&mut self) {
        let wanted = self.running.is_some() && self.config.adb_enabled;
        if wanted && self.adb.is_none() {
            let (shutdown, shutdown_rx) = watch::channel(false);
            let (wake, wake_rx) = watch::channel(0u64);
            let events = Arc::clone(&self.events);
            let report: crate::adb::AdbReport = Arc::new(move |devices, error| {
                events(RuntimeEvent::AdbState { devices, error });
            });
            let task = tokio::spawn(crate::adb::reverse_loop(
                self.config.adb.clone(),
                self.config.port,
                shutdown_rx,
                wake_rx,
                report,
            ));
            self.adb = Some(AdbTask {
                shutdown,
                wake,
                task,
            });
        } else if !wanted {
            if self.adb.is_some() {
                self.stop_adb().await;
            } else {
                self.emit(RuntimeEvent::AdbState {
                    devices: Vec::new(),
                    error: None,
                });
            }
        }
    }

    fn helper(&self) -> Option<Arc<HelperHandle>> {
        self.running
            .as_ref()
            .map(|running| Arc::clone(&running.helper))
    }

    fn refresh_devices(&mut self) {
        let Some(helper) = self.helper() else {
            return;
        };
        match list_devices(&helper) {
            Ok(mut devices) => {
                apply_aliases(&mut devices, &self.aliases);
                if self.last_devices.as_ref() != Some(&devices) {
                    self.last_devices = Some(devices.clone());
                    self.emit(RuntimeEvent::Devices(devices));
                }
            }
            Err(_) => {
                // Reported once per failure streak is overkill here; the next tick retries.
                tracing::warn!("could not read the paired phones");
            }
        }
    }

    async fn handle(&mut self, command: RuntimeCommand) {
        match command {
            RuntimeCommand::OpenPairing {
                allow_media,
                allow_actions,
                allow_provision,
            } => self.open_pairing(allow_media, allow_actions, allow_provision),
            RuntimeCommand::CancelPairing => match self.pairing.take() {
                Some(pairing) => {
                    let _ = pairing.cancel.send(());
                    // The task emits PairingCancelled once the code is closed.
                    drop(pairing.task);
                }
                None => self.emit(RuntimeEvent::PairingCancelled),
            },
            RuntimeCommand::Revoke(id) => self.revoke(id).await,
            RuntimeCommand::Rename(id, name) => self.rename(id, name),
            RuntimeCommand::SendSecret {
                kind,
                name,
                value,
                replace,
                device,
            } => self.send_secret(kind, name, value, replace, device),
            RuntimeCommand::SetPaused(paused) => self.set_paused(paused).await,
            RuntimeCommand::SetAdbEnabled(enabled) => {
                self.config.adb_enabled = enabled;
                self.sync_adb().await;
            }
            RuntimeCommand::RefreshAdb => {
                if let Some(adb) = self.adb.as_ref() {
                    adb.wake.send_modify(|generation| {
                        *generation = generation.wrapping_add(1);
                    });
                }
                self.refresh_devices();
            }
            RuntimeCommand::Reload(config) => self.reload(config).await,
            RuntimeCommand::Shutdown => {}
        }
    }

    fn open_pairing(&mut self, media: bool, actions: bool, provision: bool) {
        let Some(helper) = self.helper() else {
            self.error("sharing is paused; resume it to pair a phone");
            return;
        };
        let permissions = Permissions {
            view: true,
            media,
            actions,
        };
        let addresses = vec![loopback_address(self.config.port)];
        let handle = match helper.open_pairing_with(permissions, provision, addresses) {
            Ok(handle) => handle,
            Err(error) => {
                self.error(error.to_string());
                return;
            }
        };
        let Ok(qr_payload) = handle.offer().to_uri() else {
            self.error("could not build the pairing code");
            return;
        };
        let remaining_ms = u64::try_from(handle.remaining().as_millis()).unwrap_or(u64::MAX);
        let offer = handle.offer();
        let event = RuntimeEvent::Pairing {
            code: offer.code.display(),
            address: offer.addresses.first().cloned().unwrap_or_default(),
            expires_at: unix_ms().saturating_add(remaining_ms),
            qr_payload,
        };
        // Dropping the old task's sender makes it finish silently (its code was replaced).
        let (cancel, cancel_rx) = oneshot::channel();
        let task = tokio::spawn(pairing_task(
            handle,
            cancel_rx,
            helper,
            Arc::clone(&self.events),
            self.internal.clone(),
            Arc::clone(&self.aliases),
        ));
        self.pairing = Some(PairingTask { cancel, task });
        self.emit(event);
    }

    async fn revoke(&mut self, id: Ident) {
        let Some(helper) = self.helper() else {
            self.error("sharing is paused; resume it to manage phones");
            return;
        };
        match helper.revoke(&id).await {
            Ok(true) => {
                if self.aliases.contains_key(id.as_str()) {
                    let mut aliases = (*self.aliases).clone();
                    aliases.remove(id.as_str());
                    self.aliases = Arc::new(aliases);
                    save_aliases(&self.config.data_dir, &self.aliases);
                }
                self.refresh_devices();
            }
            Ok(false) => self.error("unknown device"),
            Err(_) => self.error("could not revoke the device"),
        }
    }

    fn rename(&mut self, id: Ident, name: String) {
        let Some(helper) = self.helper() else {
            self.error("sharing is paused; resume it to manage phones");
            return;
        };
        let known = helper
            .devices()
            .map(|phones| phones.iter().any(|phone| phone.id == id))
            .unwrap_or(false);
        if !known {
            self.error("unknown device");
            return;
        }
        let name = name.trim().to_string();
        if !name.is_empty() && !valid_name(&name) {
            self.error("a name is 1 to 64 characters without control characters");
            return;
        }
        let mut aliases = (*self.aliases).clone();
        if name.is_empty() {
            aliases.remove(id.as_str());
        } else {
            aliases.insert(id.as_str().to_string(), name);
        }
        self.aliases = Arc::new(aliases);
        save_aliases(&self.config.data_dir, &self.aliases);
        self.refresh_devices();
    }

    fn send_secret(
        &mut self,
        kind: ProvisionKind,
        name: Option<String>,
        value: Zeroizing<String>,
        replace: bool,
        device: Option<Ident>,
    ) {
        let Some(helper) = self.helper() else {
            self.emit(RuntimeEvent::SecretResult {
                results: Vec::new(),
                error: Some("sharing is paused; resume it to send secrets".to_string()),
            });
            return;
        };
        tracing::info!(kind = kind.label(), "sending a secret to the phone");
        let events = Arc::clone(&self.events);
        let aliases = Arc::clone(&self.aliases);
        self.secrets.spawn(async move {
            let outcome = crate::provision::send_provision(
                &helper,
                kind,
                name,
                value,
                replace,
                device.as_ref(),
            )
            .await;
            let event = match outcome {
                Ok(outcomes) => RuntimeEvent::SecretResult {
                    results: outcomes
                        .into_iter()
                        .map(|outcome| SecretOutcome {
                            device_name: aliases
                                .get(outcome.phone_id.as_str())
                                .cloned()
                                .unwrap_or(outcome.phone_name),
                            device_id: outcome.phone_id,
                            status: secret_status(outcome.status),
                        })
                        .collect(),
                    error: None,
                },
                Err(error) => RuntimeEvent::SecretResult {
                    results: Vec::new(),
                    error: Some(error.to_string()),
                },
            };
            events(event);
        });
    }

    async fn set_paused(&mut self, paused: bool) {
        if paused {
            self.config.paused = true;
            if self.running.is_some() {
                self.stop_helper().await;
                tracing::info!("sharing is paused");
            }
            self.emit(RuntimeEvent::Paused(true));
        } else {
            self.config.paused = false;
            if self.running.is_none() {
                if let Err(message) = self.start_helper().await {
                    self.config.paused = true;
                    self.error(message);
                    self.emit(RuntimeEvent::Paused(true));
                    return;
                }
                tracing::info!("sharing resumed");
            }
            self.sync_adb().await;
            self.emit(RuntimeEvent::Paused(false));
        }
    }

    async fn reload(&mut self, mut config: Config) {
        if let Err(message) = validate(&config) {
            self.error(message);
            return;
        }
        // The lock and the helper's state live in the data folder; it stays as started.
        config.data_dir = self.config.data_dir.clone();
        let was_paused = self.config.paused;
        self.stop_helper().await;
        self.config = config;
        if self.config.paused {
            if !was_paused {
                self.emit(RuntimeEvent::Paused(true));
            }
            return;
        }
        match self.start_helper().await {
            Ok(()) => {
                self.sync_adb().await;
                if was_paused {
                    self.emit(RuntimeEvent::Paused(false));
                }
            }
            Err(message) => {
                self.config.paused = true;
                self.error(message);
                self.emit(RuntimeEvent::Paused(true));
            }
        }
    }
}

/// Waits for the open code's outcome (or a cancel) and reports it.
async fn pairing_task(
    mut handle: PairingHandle,
    mut cancel: oneshot::Receiver<()>,
    helper: Arc<HelperHandle>,
    events: Events,
    internal: mpsc::UnboundedSender<Internal>,
    aliases: Arc<HashMap<String, String>>,
) {
    let outcome = tokio::select! {
        outcome = handle.wait() => outcome,
        result = &mut cancel => {
            handle.cancel();
            if result.is_err() {
                // Replaced by a newer code: that code reports for itself.
                return;
            }
            PairingOutcome::Cancelled
        }
    };
    match outcome {
        PairingOutcome::Paired { name, .. } => {
            tracing::info!("a phone paired");
            match latest_device(&helper, &name, &aliases) {
                Some(device) => events(RuntimeEvent::PairingDone { device }),
                None => events(RuntimeEvent::Error(
                    "a phone paired but could not be read back".to_string(),
                )),
            }
            let _ = internal.send(Internal::RefreshDevices);
        }
        PairingOutcome::Expired => {
            tracing::info!("pairing code expired");
            events(RuntimeEvent::PairingCancelled);
        }
        PairingOutcome::Cancelled | PairingOutcome::Pending => {
            events(RuntimeEvent::PairingCancelled);
        }
        PairingOutcome::Replaced => {}
    }
}

/// The most recently paired phone with this name.
fn latest_device(
    helper: &HelperHandle,
    name: &str,
    aliases: &HashMap<String, String>,
) -> Option<DeviceInfo> {
    let phone = helper
        .devices()
        .ok()?
        .into_iter()
        .filter(|phone| phone.name == name)
        .max_by_key(|phone| phone.paired_at)?;
    let mut devices = vec![DeviceInfo {
        connected: helper.is_connected(&phone.id),
        id: phone.id,
        name: phone.name,
        permissions: phone.permissions,
        provision: phone.provision,
    }];
    apply_aliases(&mut devices, aliases);
    devices.pop()
}

fn secret_status(status: ProvisionStatus) -> SecretStatus {
    match status {
        ProvisionStatus::Stored => SecretStatus::Stored,
        ProvisionStatus::Rejected(reason) => SecretStatus::Rejected(reason),
        ProvisionStatus::NotPermitted => SecretStatus::NotPermitted,
        ProvisionStatus::NotConnected => SecretStatus::NotConnected,
        ProvisionStatus::NoAnswer => SecretStatus::NoAnswer,
    }
}

fn apply_aliases(devices: &mut [DeviceInfo], aliases: &HashMap<String, String>) {
    for device in devices {
        if let Some(alias) = aliases.get(device.id.as_str()) {
            device.name.clone_from(alias);
        }
    }
}

fn load_aliases(data_dir: &Path) -> HashMap<String, String> {
    fs::read_to_string(data_dir.join(ALIASES_FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_aliases(data_dir: &Path, aliases: &HashMap<String, String>) {
    let path: PathBuf = data_dir.join(ALIASES_FILE);
    let result = serde_json::to_string_pretty(aliases)
        .map_err(|_| ())
        .and_then(|text| fs::write(&path, text).map_err(|_| ()));
    if result.is_err() {
        tracing::warn!("could not save phone names");
    }
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// Address the phone types in, reached through `adb reverse`.
pub fn loopback_address(port: u16) -> String {
    format!("127.0.0.1:{port}")
}

fn acquire_lock(data_dir: &Path) -> Result<File, String> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(data_dir.join("helper.lock"))
        .map_err(|_| format!("could not open lock in {}", data_dir.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(fs::TryLockError::WouldBlock) => {
            Err("another glance-helper is already using this data folder".to_string())
        }
        Err(_) => Err("could not lock the data folder".to_string()),
    }
}

/// Starts the enabled modules; one that fails is logged and skipped.
fn build_modules(config: &Config) -> Vec<Box<dyn Module>> {
    let modules = &config.modules;
    let mut list: Vec<Box<dyn Module>> = Vec::new();
    if modules.media {
        match MediaModule::new() {
            Ok(module) => list.push(Box::new(
                module.with_levels_file(config.data_dir.join("media-levels.json")),
            )),
            Err(error) => tracing::warn!("media module not started: {error}"),
        }
    }
    if modules.system {
        match WindowsSystemModule::new() {
            Ok(module) => list.push(Box::new(module)),
            Err(error) => tracing::warn!("system module not started: {error}"),
        }
    }
    // Each phone still needs the "Allow actions" permission from its pairing.
    match crate::actions::ActionsModule::new() {
        Ok(module) => list.push(Box::new(module)),
        Err(error) => tracing::warn!("actions module not started: {error}"),
    }
    // The usage modules publish nothing until their files exist, so they always run.
    let claude = ClaudeUsageConfig {
        tap_file: config.claude_tap_file.clone(),
        ..ClaudeUsageConfig::default()
    };
    match ClaudeUsageModule::with_config(claude) {
        Ok(module) => list.push(Box::new(module)),
        Err(error) => tracing::warn!(module = "claude_usage", "module disabled: {error}"),
    }
    let codex = CodexUsageConfig {
        sessions_dir: config.codex_sessions_dir.clone(),
        ..CodexUsageConfig::default()
    };
    match CodexUsageModule::with_config(codex) {
        Ok(module) => list.push(Box::new(module)),
        Err(error) => tracing::warn!(module = "codex_usage", "module disabled: {error}"),
    }
    let activity = AiActivityConfig {
        claude_dir: None,
        codex_dir: config.codex_sessions_dir.clone(),
        opencode_dir: None,
    };
    match AiActivityModule::new(activity) {
        Ok(module) => list.push(Box::new(module)),
        Err(error) => tracing::warn!(module = "ai_activity", "module disabled: {error}"),
    }
    match OpencodeUsageModule::new(OpencodeUsageConfig::default()) {
        Ok(module) => list.push(Box::new(module)),
        Err(error) => tracing::warn!(module = "opencode_usage", "module disabled: {error}"),
    }
    if modules.github {
        let github = GithubConfig {
            token_file: None,
            repos: Vec::new(),
        };
        match GithubModule::new(github) {
            Ok(module) => list.push(Box::new(module)),
            Err(error) => tracing::info!(module = "github", "module not started: {error}"),
        }
    }
    list
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::config::ModulesConfig;
    use glance_helper_core::Store;
    use std::sync::Mutex;
    use std::sync::mpsc::{Receiver, channel};

    fn free_port() -> u16 {
        std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    fn test_config(tag: &str) -> Config {
        let dir = std::env::temp_dir().join(format!("glance-runtime-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut config = Config::with_defaults(dir);
        config.name = "Test PC".to_string();
        config.port = free_port();
        config.adb_enabled = false;
        config.modules = ModulesConfig {
            media: false,
            system: false,
            github: false,
        };
        config
    }

    fn collect() -> (
        impl Fn(RuntimeEvent) + Send + Sync + 'static,
        Receiver<RuntimeEvent>,
    ) {
        let (tx, rx) = channel();
        let tx = Mutex::new(tx);
        (
            move |event| {
                if let Ok(tx) = tx.lock() {
                    let _ = tx.send(event);
                }
            },
            rx,
        )
    }

    /// Next event matching `pick`, skipping others, within 10 s.
    fn wait_for<T>(
        rx: &Receiver<RuntimeEvent>,
        mut pick: impl FnMut(&RuntimeEvent) -> Option<T>,
    ) -> T {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let event = rx
                .recv_timeout(left)
                .expect("timed out waiting for an event");
            if let Some(found) = pick(&event) {
                return found;
            }
        }
    }

    #[test]
    fn command_debug_hides_secret_values() {
        let command = RuntimeCommand::SendSecret {
            kind: ProvisionKind::GithubToken,
            name: None,
            value: Zeroizing::new("ghp_supersecret".to_string()),
            replace: true,
            device: None,
        };
        let text = format!("{command:?}");
        assert!(!text.contains("ghp_supersecret"));
        assert!(text.contains("redacted"));
    }

    #[test]
    fn aliases_override_names() {
        let id = Ident::parse("abc123").unwrap();
        let mut devices = vec![DeviceInfo {
            id: id.clone(),
            name: "Pixel".to_string(),
            permissions: Permissions::default(),
            provision: false,
            connected: false,
        }];
        let aliases = HashMap::from([(id.as_str().to_string(), "Kitchen phone".to_string())]);
        apply_aliases(&mut devices, &aliases);
        assert_eq!(devices[0].name, "Kitchen phone");
    }

    #[test]
    fn runtime_lifecycle() {
        let config = test_config("life");
        let data_dir = config.data_dir.clone();
        let (callback, rx) = collect();
        let handle = start(config.clone(), callback).unwrap();
        let listen = wait_for(&rx, |event| match event {
            RuntimeEvent::Started { listen } => Some(*listen),
            _ => None,
        });
        assert_eq!(listen, SocketAddr::from((Ipv4Addr::LOCALHOST, config.port)));
        assert!(control_path(&data_dir).exists());
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Devices(list) if list.is_empty()).then_some(())
        });

        // A second runtime on the same data folder is refused.
        let (second_callback, _second_rx) = collect();
        let error = start(config, second_callback).err().unwrap();
        assert!(error.message().contains("already using"), "{error}");

        // Pairing opens and cancels.
        assert!(handle.send(RuntimeCommand::OpenPairing {
            allow_media: true,
            allow_actions: false,
            allow_provision: true,
        }));
        let (code, address, qr, expires_at) = wait_for(&rx, |event| match event {
            RuntimeEvent::Pairing {
                code,
                address,
                qr_payload,
                expires_at,
            } => Some((
                code.clone(),
                address.clone(),
                qr_payload.clone(),
                *expires_at,
            )),
            _ => None,
        });
        assert_eq!(code.len(), 14);
        assert!(address.starts_with("127.0.0.1:"));
        assert!(qr.starts_with("glance:"), "{qr}");
        assert!(expires_at > unix_ms());
        handle.send(RuntimeCommand::CancelPairing);
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::PairingCancelled).then_some(())
        });

        // Unknown phone.
        handle.send(RuntimeCommand::Revoke(Ident::parse("nobody").unwrap()));
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Error(_)).then_some(())
        });
        handle.send(RuntimeCommand::SendSecret {
            kind: ProvisionKind::GithubToken,
            name: None,
            value: Zeroizing::new("ghp_x".to_string()),
            replace: true,
            device: None,
        });
        let error = wait_for(&rx, |event| match event {
            RuntimeEvent::SecretResult { error, .. } => Some(error.clone()),
            _ => None,
        });
        assert!(error.is_some());

        // Pause stops listening and removes the control file; resume restores both.
        handle.send(RuntimeCommand::SetPaused(true));
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Paused(true)).then_some(())
        });
        assert!(!control_path(&data_dir).exists());
        handle.send(RuntimeCommand::SetPaused(false));
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Paused(false)).then_some(())
        });
        assert!(control_path(&data_dir).exists());

        // Reload with another port.
        let mut next = test_config("life");
        next.data_dir = data_dir.clone();
        next.port = free_port();
        handle.send(RuntimeCommand::Reload(next.clone()));
        let listen = wait_for(&rx, |event| match event {
            RuntimeEvent::Started { listen } => Some(*listen),
            _ => None,
        });
        assert_eq!(listen.port(), next.port);

        assert!(handle.shutdown(Duration::from_secs(10)));
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Stopped).then_some(())
        });
        assert!(!control_path(&data_dir).exists());
        let _ = fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn paused_config_starts_without_listening() {
        let mut config = test_config("paused");
        config.paused = true;
        let data_dir = config.data_dir.clone();
        let (callback, rx) = collect();
        let handle = start(config, callback).unwrap();
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Paused(true)).then_some(())
        });
        assert!(!control_path(&data_dir).exists());
        handle.send(RuntimeCommand::OpenPairing {
            allow_media: false,
            allow_actions: false,
            allow_provision: false,
        });
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Error(_)).then_some(())
        });
        assert!(handle.shutdown(Duration::from_secs(10)));
        let _ = fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn loopback_address_is_the_usb_endpoint() {
        assert_eq!(loopback_address(47801), "127.0.0.1:47801");
        assert_eq!(loopback_address(0), "127.0.0.1:0");
    }

    #[test]
    fn unix_time_is_in_milliseconds() {
        // Well past 2023 and far below a year-10000 overflow.
        assert!(unix_ms() > 1_700_000_000_000);
    }

    #[test]
    fn secret_statuses_map_one_to_one() {
        assert_eq!(secret_status(ProvisionStatus::Stored), SecretStatus::Stored);
        assert_eq!(
            secret_status(ProvisionStatus::Rejected("no".to_string())),
            SecretStatus::Rejected("no".to_string())
        );
        assert_eq!(
            secret_status(ProvisionStatus::NotPermitted),
            SecretStatus::NotPermitted
        );
        assert_eq!(
            secret_status(ProvisionStatus::NotConnected),
            SecretStatus::NotConnected
        );
        assert_eq!(
            secret_status(ProvisionStatus::NoAnswer),
            SecretStatus::NoAnswer
        );
    }

    #[test]
    fn aliases_load_save_and_apply() {
        let dir = std::env::temp_dir().join(format!("glance-aliases-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        assert!(load_aliases(&dir).is_empty());
        let aliases = HashMap::from([("abc123".to_string(), "Desk".to_string())]);
        save_aliases(&dir, &aliases);
        assert_eq!(load_aliases(&dir), aliases);
        // A damaged file is ignored.
        fs::write(dir.join(ALIASES_FILE), "not json").unwrap();
        assert!(load_aliases(&dir).is_empty());
        // A missing folder is only logged, never fatal.
        save_aliases(&dir.join("missing"), &aliases);

        let phone = |id: &str, name: &str| DeviceInfo {
            id: Ident::parse(id).unwrap(),
            name: name.to_string(),
            permissions: Permissions::default(),
            provision: false,
            connected: false,
        };
        let mut devices = vec![phone("abc123", "Pixel"), phone("zzz999", "Tablet")];
        apply_aliases(&mut devices, &aliases);
        assert_eq!(devices[0].name, "Desk");
        assert_eq!(devices[1].name, "Tablet");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn command_debug_covers_every_variant() {
        let id = Ident::parse("abc123").unwrap();
        assert_eq!(
            format!("{:?}", RuntimeCommand::CancelPairing),
            "CancelPairing"
        );
        let revoke = format!("{:?}", RuntimeCommand::Revoke(id.clone()));
        assert!(revoke.contains("abc123"), "{revoke}");
        let rename = format!("{:?}", RuntimeCommand::Rename(id, "Desk".to_string()));
        assert!(
            rename.contains("abc123") && rename.contains("Desk"),
            "{rename}"
        );
        assert_eq!(
            format!("{:?}", RuntimeCommand::SetPaused(true)),
            "SetPaused(true)"
        );
        assert_eq!(
            format!("{:?}", RuntimeCommand::SetAdbEnabled(false)),
            "SetAdbEnabled(false)"
        );
        assert_eq!(format!("{:?}", RuntimeCommand::Shutdown), "Shutdown");
        let text = format!(
            "{:?}",
            RuntimeCommand::OpenPairing {
                allow_media: true,
                allow_actions: false,
                allow_provision: true,
            }
        );
        assert!(text.contains("allow_media: true"), "{text}");
        assert!(text.contains("allow_provision: true"), "{text}");
        let text = format!(
            "{:?}",
            RuntimeCommand::Reload(Config::with_defaults(PathBuf::from("d")))
        );
        assert!(text.starts_with("Reload("), "{text}");
    }

    #[test]
    fn invalid_config_is_refused_before_starting() {
        let mut config = test_config("invalid");
        config.name.clear();
        let (callback, _rx) = collect();
        let error = start(config, callback).err().unwrap();
        assert_eq!(
            error.to_string(),
            "name must be 1 to 64 characters without control characters"
        );
        assert_eq!(error.message(), error.to_string());
    }

    #[test]
    fn busy_port_is_reported() {
        let first = test_config("port-first");
        let first_dir = first.data_dir.clone();
        let mut second = test_config("port-second");
        second.port = first.port;
        let second_dir = second.data_dir.clone();
        let (callback, rx) = collect();
        let handle = start(first, callback).unwrap();
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Started { .. }).then_some(())
        });
        let (callback, _rx) = collect();
        let error = start(second, callback).err().unwrap();
        assert!(
            error.message().contains("could not bind"),
            "{}",
            error.message()
        );
        assert!(handle.shutdown(Duration::from_secs(10)));
        let _ = fs::remove_dir_all(&first_dir);
        let _ = fs::remove_dir_all(&second_dir);
    }

    #[test]
    fn paused_runtime_refuses_commands() {
        let mut config = test_config("paused-commands");
        config.paused = true;
        let data_dir = config.data_dir.clone();
        let (callback, rx) = collect();
        let handle = start(config, callback).unwrap();
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Paused(true)).then_some(())
        });
        // The first empty adb state comes from starting paused.
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::AdbState { devices, error: None } if devices.is_empty())
                .then_some(())
        });

        let id = Ident::parse("abc123").unwrap();
        handle.send(RuntimeCommand::Revoke(id.clone()));
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Error(text) if text.contains("paused")).then_some(())
        });
        handle.send(RuntimeCommand::Rename(id, "Desk".to_string()));
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Error(text) if text.contains("paused")).then_some(())
        });
        handle.send(RuntimeCommand::SendSecret {
            kind: ProvisionKind::GithubToken,
            name: None,
            value: Zeroizing::new("ghp_x".to_string()),
            replace: true,
            device: None,
        });
        wait_for(&rx, |event| {
            matches!(
                event,
                RuntimeEvent::SecretResult { error: Some(text), .. } if text.contains("paused")
            )
            .then_some(())
        });
        // Cancelling with no open code still answers.
        handle.send(RuntimeCommand::CancelPairing);
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::PairingCancelled).then_some(())
        });
        // Adb stays off while paused; the state is reported again.
        handle.send(RuntimeCommand::SetAdbEnabled(false));
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::AdbState { devices, error: None } if devices.is_empty())
                .then_some(())
        });
        assert!(handle.shutdown(Duration::from_secs(10)));
        let _ = fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn pairing_codes_replace_each_other() {
        let config = test_config("pairing-replace");
        let data_dir = config.data_dir.clone();
        let (callback, rx) = collect();
        let handle = start(config, callback).unwrap();
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Started { .. }).then_some(())
        });
        let open = || RuntimeCommand::OpenPairing {
            allow_media: false,
            allow_actions: false,
            allow_provision: false,
        };
        handle.send(open());
        let first = wait_for(&rx, |event| match event {
            RuntimeEvent::Pairing { code, .. } => Some(code.clone()),
            _ => None,
        });
        handle.send(open());
        let second = wait_for(&rx, |event| match event {
            RuntimeEvent::Pairing { code, .. } => Some(code.clone()),
            _ => None,
        });
        assert_ne!(first, second);
        // The replaced code does not send its own cancellation.
        handle.send(RuntimeCommand::CancelPairing);
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::PairingCancelled).then_some(())
        });
        assert!(handle.shutdown(Duration::from_secs(10)));
        let _ = fs::remove_dir_all(&data_dir);
    }

    /// Pairs a fake phone in the data folder so device commands have a target.
    fn add_test_phone(data_dir: &Path) -> Ident {
        let (store, _identity) = Store::open(data_dir).unwrap();
        store
            .add_phone("Pixel", [7u8; 32], Permissions::default(), 1)
            .unwrap()
            .id
    }

    #[test]
    fn paired_phone_aliases_secret_and_revoke() {
        let config = test_config("phones");
        let data_dir = config.data_dir.clone();
        let phone = add_test_phone(&data_dir);
        save_aliases(
            &data_dir,
            &HashMap::from([(phone.as_str().to_string(), "Saved name".to_string())]),
        );
        let (callback, rx) = collect();
        let handle = start(config, callback).unwrap();
        // A saved alias is applied to the first device list.
        wait_for(&rx, |event| match event {
            RuntimeEvent::Devices(list) if list.len() == 1 && list[0].name == "Saved name" => {
                Some(())
            }
            _ => None,
        });

        handle.send(RuntimeCommand::Rename(
            phone.clone(),
            "Kitchen phone".to_string(),
        ));
        wait_for(&rx, |event| match event {
            RuntimeEvent::Devices(list) if list[0].name == "Kitchen phone" => Some(()),
            _ => None,
        });
        assert_eq!(
            load_aliases(&data_dir)
                .get(phone.as_str())
                .map(String::as_str),
            Some("Kitchen phone")
        );

        // Invalid names are refused.
        handle.send(RuntimeCommand::Rename(
            phone.clone(),
            "bad\nname".to_string(),
        ));
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Error(text) if text.contains("1 to 64")).then_some(())
        });

        // An empty name removes the alias.
        handle.send(RuntimeCommand::Rename(phone.clone(), String::new()));
        wait_for(&rx, |event| match event {
            RuntimeEvent::Devices(list) if list[0].name == "Pixel" => Some(()),
            _ => None,
        });
        assert!(load_aliases(&data_dir).is_empty());

        // A phone without the provision grant is refused per phone, with its alias applied.
        handle.send(RuntimeCommand::Rename(phone.clone(), "Desk".to_string()));
        wait_for(&rx, |event| match event {
            RuntimeEvent::Devices(list) if list[0].name == "Desk" => Some(()),
            _ => None,
        });
        handle.send(RuntimeCommand::SendSecret {
            kind: ProvisionKind::GithubToken,
            name: None,
            value: Zeroizing::new("ghp_x".to_string()),
            replace: true,
            device: Some(phone.clone()),
        });
        let results = wait_for(&rx, |event| match event {
            RuntimeEvent::SecretResult {
                results,
                error: None,
            } => Some(results.clone()),
            _ => None,
        });
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].device_id, phone);
        assert_eq!(results[0].device_name, "Desk");
        assert_eq!(results[0].status, SecretStatus::NotPermitted);

        // Revoking drops the phone and its alias.
        handle.send(RuntimeCommand::Revoke(phone.clone()));
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Devices(list) if list.is_empty()).then_some(())
        });
        assert!(load_aliases(&data_dir).is_empty());
        // The phone is gone now.
        handle.send(RuntimeCommand::Rename(phone, "x".to_string()));
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Error(text) if text == "unknown device").then_some(())
        });

        assert!(handle.shutdown(Duration::from_secs(10)));
        let _ = fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn reload_applies_pause_and_resume() {
        let config = test_config("reload");
        let data_dir = config.data_dir.clone();
        let (callback, rx) = collect();
        let handle = start(config.clone(), callback).unwrap();
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Started { .. }).then_some(())
        });

        // An invalid config is refused and the runtime keeps running.
        let mut bad = config.clone();
        bad.name.clear();
        handle.send(RuntimeCommand::Reload(bad));
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Error(text) if text.contains("name")).then_some(())
        });

        // Reloading into paused stops listening.
        let mut paused = config.clone();
        paused.paused = true;
        handle.send(RuntimeCommand::Reload(paused));
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Paused(true)).then_some(())
        });
        assert!(!control_path(&data_dir).exists());

        // Reloading from paused resumes on the new port.
        let mut resumed = config;
        resumed.port = free_port();
        handle.send(RuntimeCommand::Reload(resumed.clone()));
        let listen = wait_for(&rx, |event| match event {
            RuntimeEvent::Started { listen } => Some(*listen),
            _ => None,
        });
        assert_eq!(listen.port(), resumed.port);
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Paused(false)).then_some(())
        });
        assert!(control_path(&data_dir).exists());
        assert!(handle.shutdown(Duration::from_secs(10)));
        let _ = fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn failed_resume_reports_and_stays_paused() {
        let config = test_config("resume-fail");
        let data_dir = config.data_dir.clone();
        let (callback, rx) = collect();
        let handle = start(config.clone(), callback).unwrap();
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Started { .. }).then_some(())
        });

        // Hold a port so the reload cannot bind it.
        let holder = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let busy = holder.local_addr().unwrap().port();
        let mut next = config;
        next.port = busy;
        handle.send(RuntimeCommand::Reload(next));
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Error(text) if text.contains("could not bind"))
                .then_some(())
        });
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Paused(true)).then_some(())
        });

        // Resuming fails while the port is still taken.
        handle.send(RuntimeCommand::SetPaused(false));
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Error(text) if text.contains("could not bind"))
                .then_some(())
        });
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Paused(true)).then_some(())
        });

        // Once the port is free, resume works.
        drop(holder);
        handle.send(RuntimeCommand::SetPaused(false));
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Paused(false)).then_some(())
        });
        assert!(handle.shutdown(Duration::from_secs(10)));
        let _ = fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn shutdown_stops_commands_and_joins() {
        let config = test_config("shutdown");
        let data_dir = config.data_dir.clone();
        let (callback, rx) = collect();
        let handle = start(config, callback).unwrap();
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Started { .. }).then_some(())
        });
        assert!(handle.send(RuntimeCommand::Shutdown));
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Stopped).then_some(())
        });
        // The runtime thread ends after the event; shutdown joins it.
        assert!(handle.shutdown(Duration::from_secs(1)));
        assert!(!control_path(&data_dir).exists());
        let _ = fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn dropping_the_handle_stops_the_runtime() {
        let config = test_config("drop");
        let data_dir = config.data_dir.clone();
        let (callback, rx) = collect();
        let handle = start(config, callback).unwrap();
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Started { .. }).then_some(())
        });
        drop(handle);
        wait_for(&rx, |event| {
            matches!(event, RuntimeEvent::Stopped).then_some(())
        });
        let _ = fs::remove_dir_all(&data_dir);
    }
}
