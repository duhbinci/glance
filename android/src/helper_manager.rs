//! Background pairing, helper connections, reconnect backoff and discovery.
//!
//! The Slint runtime never does network I/O. It sends commands through
//! [`ManagerHandle`] and reads [`ManagerSnapshot`] on the UI thread. Each paired
//! helper has its own connection task; discovery updates wake them immediately
//! when a helper appears at a new address.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use glance_client::{
    ClientError, PairedHelper, ProvisionEvent, ProvisionKind, Welcome, connect, pair, pair_typed,
};
use glance_core::Timestamp;
use glance_core::settings::{Purpose, SourceSettings};
use glance_protocol::{
    CLIENT_HELLO_TOPICS, HelperInfo, Ident, PROVISION_SCHEMA, PairingOffer, Permissions,
    RefusedReason, Secret, ServerMessage, Topic, is_valid_provision_value,
};
use serde_json::Value;
use tokio::sync::{mpsc, watch};
use tokio::task::AbortHandle;
use tokio::time::sleep;

use crate::discovery::{self, DiscoveredHelper, DiscoveryEvent, MAX_ADDRESSES};
use crate::pairing_store::{PairingStore, StoredHelper};
use crate::server_model::{
    AlertInput, ConnectionState, MediaState, ServerData, ServerView, ServerViewInput, alerts,
    home_alert_line, placeholder_server_view, server_view,
};
use crate::usage_focus::{AiActivity, UsageProvider};
use crate::work::{ShipData, WorkData};

const BACKOFF_START: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(30);
/// Manual refreshes closer together than this are ignored.
const REFRESH_COOLDOWN: Duration = Duration::from_secs(3);

/// Error starting the background helper manager.
#[derive(Debug)]
pub enum ManagerError {
    /// The background thread could not be spawned.
    Thread(std::io::Error),
    /// The async runtime could not be built.
    Runtime(String),
}

impl fmt::Display for ManagerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Thread(error) => write!(formatter, "helper manager thread failed: {error}"),
            Self::Runtime(message) => write!(formatter, "helper manager runtime failed: {message}"),
        }
    }
}

impl std::error::Error for ManagerError {}

/// Commands sent from the UI to the background manager.
enum Command {
    PairUri(String),
    PairTyped { address: String, code: String },
    Reconnect(String),
    Forget(String),
    CycleServer(i32),
    SelectServer(String),
    NetworkChanged,
    Note(String),
    Media(String),
    Shortcut(String),
    Sources(SourceSettings),
    Refresh,
    RestoreAnswered(String),
    Shutdown,
}

struct PairOutcome {
    result: Result<PairedHelper, String>,
}

#[derive(Clone)]
struct HelperSlot {
    id: Ident,
    name: String,
    version: String,
    fingerprint: [u8; 32],
    addresses: Vec<String>,
    permissions: Permissions,
    credential: Option<Secret>,
    status: ConnectionState,
    data: ServerData,
    /// See [`StoredHelper::settings_synced`].
    settings_synced: bool,
    /// Sends helper command actions to the live connection, while connected.
    actions: Option<mpsc::UnboundedSender<(Ident, Ident)>>,
}

impl HelperSlot {
    fn from_stored(stored: StoredHelper) -> Self {
        Self {
            id: stored.id,
            name: stored.name,
            version: stored.version,
            fingerprint: stored.fingerprint,
            addresses: stored.addresses,
            permissions: stored.permissions,
            credential: Some(stored.credential),
            settings_synced: stored.settings_synced,
            status: ConnectionState::Offline {
                message: "Connecting…".to_owned(),
            },
            data: ServerData::default(),
            actions: None,
        }
    }

    fn missing_credential(id: Ident) -> Self {
        let name = id.as_str().to_owned();
        Self {
            id,
            name,
            version: String::new(),
            fingerprint: [0u8; 32],
            addresses: Vec::new(),
            permissions: Permissions::default(),
            credential: None,
            settings_synced: false,
            status: ConnectionState::CredentialMissing,
            data: ServerData::default(),
            actions: None,
        }
    }

    fn from_paired(paired: PairedHelper) -> Self {
        let PairedHelper {
            helper,
            fingerprint,
            addresses,
            credential,
            permissions,
        } = paired;
        Self {
            id: helper.id,
            name: helper.name,
            version: helper.version,
            fingerprint,
            addresses,
            permissions,
            credential: Some(credential),
            settings_synced: false,
            status: ConnectionState::Offline {
                message: "Connecting…".to_owned(),
            },
            data: ServerData::default(),
            actions: None,
        }
    }

    fn to_stored(&self) -> Option<StoredHelper> {
        self.credential.clone().map(|credential| StoredHelper {
            id: self.id.clone(),
            name: self.name.clone(),
            version: self.version.clone(),
            fingerprint: self.fingerprint,
            addresses: self.addresses.clone(),
            permissions: self.permissions,
            credential,
            settings_synced: self.settings_synced,
        })
    }

    fn to_paired(&self) -> Option<PairedHelper> {
        self.credential.clone().map(|credential| PairedHelper {
            helper: HelperInfo {
                id: self.id.clone(),
                name: self.name.clone(),
                version: self.version.clone(),
            },
            fingerprint: self.fingerprint,
            addresses: self.addresses.clone(),
            credential,
            permissions: self.permissions,
        })
    }
}

struct PairingUi {
    status: String,
    busy: bool,
}

struct ManagerState {
    slots: Vec<HelperSlot>,
    selected: Option<String>,
    /// The user's choice of computer for each purpose.
    sources: SourceSettings,
    pairing: PairingUi,
    discovered: Vec<DiscoveredHelper>,
    /// Provisions waiting for the UI thread to pick them up. Never part of a snapshot.
    provisions: VecDeque<ProvisionRequest>,
    /// Provisions queued, on screen or being answered; capped at [`MAX_PENDING_PROVISIONS`].
    provision_in_flight: Arc<AtomicUsize>,
    /// The phone's settings as the paired helpers should keep them; `None` until known.
    backup: watch::Sender<Option<Value>>,
    /// Kept settings waiting for the UI thread to ask about them.
    restores: Vec<RestoreOffer>,
}

/// Settings a helper kept for this phone before it was paired again.
#[derive(Clone, Debug, PartialEq)]
pub struct RestoreOffer {
    /// Id of the helper that kept them.
    pub helper_id: String,
    /// Display name of that helper.
    pub helper_name: String,
    /// Unix seconds when they were kept.
    pub saved_at: u64,
    /// The settings, not yet checked.
    pub settings: Value,
}

/// Most provisions that may be waiting for an answer at once; extras are declined as busy.
pub const MAX_PENDING_PROVISIONS: usize = 4;

/// The helper stops waiting after 120 s, so answers older than this are not worth storing.
pub const PROVISION_STALE_AFTER: Duration = Duration::from_secs(110);

/// Answer for one provision: its id and `Ok` or the error text (never the value).
pub(crate) type ProvisionAnswer = (u64, Result<(), String>);

/// How to answer a provision on its connection. Dropping it without answering still frees its
/// slot in the pending count.
pub struct ProvisionReply {
    id: u64,
    sender: mpsc::UnboundedSender<ProvisionAnswer>,
    in_flight: Arc<AtomicUsize>,
}

impl ProvisionReply {
    /// False once the connection that carried the provision is gone.
    pub fn is_open(&self) -> bool {
        !self.sender.is_closed()
    }

    /// Sends `provision_result` to the helper. `Err` carries a short reason without the value.
    pub fn answer(self, result: Result<(), &str>) {
        let _ = self
            .sender
            .send((self.id, result.map_err(|reason| reason.to_owned())));
    }
}

impl Drop for ProvisionReply {
    fn drop(&mut self) {
        self.in_flight.fetch_sub(1, Ordering::Relaxed);
    }
}

/// A secret the helper wants to store on this phone, waiting for the user to confirm.
pub struct ProvisionRequest {
    /// Id of the paired helper that sent it.
    pub helper_id: String,
    /// Display name of that helper (the PC name).
    pub helper_name: String,
    /// When the phone received it.
    pub received: Instant,
    /// The item and its secret value. The value is redacted in debug output.
    pub event: ProvisionEvent,
    /// Answers the helper.
    pub reply: ProvisionReply,
}

impl fmt::Debug for ProvisionRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProvisionRequest")
            .field("helper", &self.helper_name)
            .field("event", &self.event)
            .finish()
    }
}

#[cfg(test)]
impl ProvisionRequest {
    /// Builds a request with a live reply channel for tests in other modules.
    pub fn test_request(
        event: ProvisionEvent,
        helper_name: &str,
    ) -> (Self, mpsc::UnboundedReceiver<ProvisionAnswer>) {
        let (sender, receiver) = mpsc::unbounded_channel();
        (
            Self {
                helper_id: "h0123456789abcdef".to_owned(),
                helper_name: helper_name.to_owned(),
                received: Instant::now(),
                event,
                reply: ProvisionReply {
                    id: 1,
                    sender,
                    in_flight: Arc::new(AtomicUsize::new(1)),
                },
            },
            receiver,
        )
    }
}

/// What to do with a provision before the user sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Triage {
    /// Show it to the user.
    Enqueue,
    /// Answer straight away with this reason; nothing is stored.
    Reject(&'static str),
}

/// Decides whether a provision may be queued, given how many are already pending.
pub fn triage_provision(event: &ProvisionEvent, pending: usize) -> Triage {
    if event.schema > PROVISION_SCHEMA
        || matches!(event.item, ProvisionKind::Unknown)
        || !event.item.is_valid()
        || !is_valid_provision_value(&event.value)
    {
        return Triage::Reject("unsupported item");
    }
    if pending >= MAX_PENDING_PROVISIONS {
        return Triage::Reject("busy");
    }
    Triage::Enqueue
}

/// Queues a provision for the UI, or returns the id and reason to decline it with.
fn enqueue_provision(
    shared: &Arc<Mutex<ManagerState>>,
    helper: &Ident,
    answers: &mpsc::UnboundedSender<ProvisionAnswer>,
    event: ProvisionEvent,
) -> Option<(u64, &'static str)> {
    let mut state = lock_state(shared);
    let pending = state.provision_in_flight.load(Ordering::Relaxed);
    if let Triage::Reject(reason) = triage_provision(&event, pending) {
        return Some((event.id, reason));
    }
    let helper_name = state
        .slots
        .iter()
        .find(|slot| &slot.id == helper)
        .map_or_else(|| helper.as_str().to_owned(), |slot| slot.name.clone());
    let in_flight = Arc::clone(&state.provision_in_flight);
    in_flight.fetch_add(1, Ordering::Relaxed);
    let reply = ProvisionReply {
        id: event.id,
        sender: answers.clone(),
        in_flight,
    };
    state.provisions.push_back(ProvisionRequest {
        helper_id: helper.as_str().to_owned(),
        helper_name,
        received: Instant::now(),
        event,
        reply,
    });
    None
}

/// One paired helper row for the pairing screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelperRow {
    /// Helper id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Connection state text.
    pub status: String,
    /// First known address and extra count.
    pub detail: String,
    /// Granted permissions text.
    pub permissions: String,
    /// True when signed in and receiving updates.
    pub connected: bool,
    /// Button label for reconnecting.
    pub reconnect_label: String,
}

/// Immutable view of the helper manager for the UI.
#[derive(Clone, Debug)]
pub struct ManagerSnapshot {
    /// Paired helpers in saved order.
    pub helpers: Vec<HelperRow>,
    /// Helpers currently seen on the local network.
    pub discovered: Vec<DiscoveredHelper>,
    /// Selected helper id.
    pub selected: Option<String>,
    /// Zero-based selected helper index.
    pub selected_index: usize,
    /// Number of paired helpers.
    pub selected_count: usize,
    /// Server page values for the selected helper, or standalone placeholder.
    pub server: ServerView,
    /// The same values for the helper that has the downloads and the media library, which need
    /// not be the selected one.
    pub library: ServerView,
    /// Home alerts.
    pub alerts: Vec<String>,
    /// Joined Home alert line.
    pub home_alert: String,
    /// Pairing flow status text.
    pub pairing_status: String,
    /// True while a QR or typed pair attempt is running.
    pub pairing_busy: bool,
    /// Selected helper permissions, or all false when none is selected.
    pub permissions: Permissions,
    /// Computer the Shortcuts page acts on, or what is missing for it.
    pub shortcuts: Result<String, &'static str>,
    /// Fresh media value from the helper for music.
    pub media: Option<MediaState>,
    /// Fresh AI usage from the helper for it.
    pub usage: Vec<UsageProvider>,
    /// Last AI activity from the same helper.
    pub ai_activity: Option<AiActivity>,
    /// Fresh AI sessions and GitHub review work from the selected helper.
    pub work: Option<WorkData>,
    /// Fresh merged PRs and failed Actions runs from the selected helper.
    pub ship: Option<ShipData>,
}

/// Cloneable command/snapshot handle shared with the UI and QR bridge.
#[derive(Clone)]
pub struct ManagerHandle {
    sender: mpsc::UnboundedSender<Command>,
    shared: Arc<Mutex<ManagerState>>,
}

impl ManagerHandle {
    fn send(&self, command: Command) -> bool {
        if self.sender.send(command).is_ok() {
            return true;
        }
        let mut state = lock_state(&self.shared);
        state.pairing.busy = false;
        state.pairing.status = "Helper service stopped".to_owned();
        false
    }

    /// Starts pairing from a scanned `glance://pair` URI.
    pub fn pair_uri(&self, uri: impl Into<String>) -> bool {
        self.send(Command::PairUri(uri.into()))
    }

    /// Starts typed pairing with an address and 12-character code.
    pub fn pair_typed(&self, address: impl Into<String>, code: impl Into<String>) -> bool {
        self.send(Command::PairTyped {
            address: address.into(),
            code: code.into(),
        })
    }

    /// Reconnects one paired helper now, resetting its backoff.
    pub fn reconnect(&self, id: impl Into<String>) -> bool {
        self.send(Command::Reconnect(id.into()))
    }

    /// Forgets one paired helper and removes its stored credential.
    pub fn forget(&self, id: impl Into<String>) -> bool {
        self.send(Command::Forget(id.into()))
    }

    /// Moves the Server page picker forward or backward.
    pub fn cycle_server(&self, delta: i32) -> bool {
        self.send(Command::CycleServer(delta))
    }

    /// Selects one paired helper for the Server page.
    pub fn select_server(&self, id: impl Into<String>) -> bool {
        self.send(Command::SelectServer(id.into()))
    }

    /// Retries disconnected helpers immediately after a network change.
    pub fn network_changed(&self) -> bool {
        self.send(Command::NetworkChanged)
    }

    /// Shows a local message in the pairing flow status line.
    pub fn note(&self, message: impl Into<String>) -> bool {
        self.send(Command::Note(message.into()))
    }

    /// Runs a Shortcuts tile on the computer chosen for them. Does nothing without one.
    pub fn shortcut(&self, id: impl Into<String>) -> bool {
        self.send(Command::Shortcut(id.into()))
    }

    /// Sets which computer serves what.
    pub fn set_sources(&self, sources: SourceSettings) -> bool {
        self.send(Command::Sources(sources))
    }

    /// Sends a media module action such as play_pause to the helper
    /// for music. Does nothing when the helper lacks the media permission or is
    /// not connected.
    pub fn media_action(&self, action: impl Into<String>) -> bool {
        self.send(Command::Media(action.into()))
    }

    /// Manual page refresh for the selected helper. A connected one is asked to
    /// send its latest values again; one waiting to reconnect retries now.
    /// Never drops a live connection, and repeated presses are ignored.
    pub fn refresh(&self) -> bool {
        self.send(Command::Refresh)
    }

    /// Takes the provisions received since the last call, oldest first. The UI thread shows
    /// them one at a time and answers each through its [`ProvisionReply`].
    pub fn take_provisions(&self) -> Vec<ProvisionRequest> {
        lock_state(&self.shared).provisions.drain(..).collect()
    }

    /// Sets what the paired helpers keep of the settings. Sent to them only when it changed.
    pub fn set_backup(&self, settings: Value) {
        lock_state(&self.shared).backup.send_if_modified(|kept| {
            let changed = kept.as_ref() != Some(&settings);
            if changed {
                *kept = Some(settings);
            }
            changed
        });
    }

    /// Takes the settings offered since the last call. Answer each with
    /// [`Self::restore_answered`]; until then that helper keeps what it has.
    pub fn take_restores(&self) -> Vec<RestoreOffer> {
        std::mem::take(&mut lock_state(&self.shared).restores)
    }

    /// The user took or refused the settings of this helper, which now keeps the current ones.
    pub fn restore_answered(&self, id: impl Into<String>) -> bool {
        self.send(Command::RestoreAnswered(id.into()))
    }

    /// Builds a current UI snapshot.
    pub fn snapshot(&self) -> ManagerSnapshot {
        let state = lock_state(&self.shared);
        let now = Instant::now();
        let alert_inputs: Vec<AlertInput<'_>> = state
            .slots
            .iter()
            .map(|slot| AlertInput {
                name: &slot.name,
                connected: slot.status.is_connected(),
                data: Some(&slot.data),
            })
            .collect();
        let alerts = alerts(&alert_inputs, now);
        let home_alert = home_alert_line(&alerts);

        let helpers = state
            .slots
            .iter()
            .map(|slot| HelperRow {
                id: slot.id.as_str().to_owned(),
                name: slot.name.clone(),
                status: slot.status.status_text(),
                detail: format_detail(slot),
                permissions: format_permissions(slot.permissions),
                connected: slot.status.is_connected(),
                reconnect_label: "Reconnect".to_owned(),
            })
            .collect();

        let selected_index = state
            .selected
            .as_deref()
            .and_then(|id| state.slots.iter().position(|slot| slot.id.as_str() == id))
            .or_else(|| (!state.slots.is_empty()).then_some(0))
            .unwrap_or(0);
        let selected_slot = state
            .selected
            .as_deref()
            .and_then(|id| state.slots.iter().find(|slot| slot.id.as_str() == id))
            .or_else(|| state.slots.first());
        let selected = state
            .selected
            .clone()
            .or_else(|| selected_slot.map(|slot| slot.id.as_str().to_owned()));
        let view_of = |index: usize| match state.slots.get(index) {
            Some(slot) => server_view(ServerViewInput {
                name: Some(&slot.name),
                index,
                count: state.slots.len(),
                connection: Some(&slot.status),
                data: &slot.data,
                now,
                now_wall: Timestamp::now(),
            }),
            None => placeholder_server_view(),
        };
        let server = view_of(selected_index);
        let source = |purpose| source_index(&state.slots, &state.sources, purpose, selected_index);
        let library = match source(Purpose::Library) {
            index if index == selected_index => server.clone(),
            index => view_of(index),
        };
        let permissions = selected_slot
            .map(|slot| slot.permissions)
            .unwrap_or_default();
        let media = state
            .slots
            .get(source(Purpose::Music))
            .and_then(|slot| slot.data.media(now, slot.status.is_connected()));
        let shortcuts = shortcuts_target(state.slots.get(source(Purpose::Shortcuts)));
        let usage_slot = state.slots.get(source(Purpose::Usage));
        let usage = usage_slot
            .map(|slot| slot.data.usage(now, slot.status.is_connected()))
            .unwrap_or_default();
        let ai_activity = usage_slot.and_then(|slot| slot.data.ai_activity().cloned());
        let work = selected_slot
            .and_then(|slot| slot.data.work(now, slot.status.is_connected()))
            .cloned();
        let ship = selected_slot
            .and_then(|slot| slot.data.ship(now, slot.status.is_connected()))
            .cloned();

        ManagerSnapshot {
            helpers,
            discovered: state.discovered.clone(),
            selected,
            selected_index,
            selected_count: state.slots.len(),
            server,
            library,
            alerts,
            home_alert,
            pairing_status: state.pairing.status.clone(),
            pairing_busy: state.pairing.busy,
            permissions,
            shortcuts,
            media,
            usage,
            ai_activity,
            work,
            ship,
        }
    }
}

/// Module that runs the Shortcuts tiles on a computer.
const ACTIONS_MODULE: &str = "actions";

fn has_module(slot: &HelperSlot, names: &[&str]) -> bool {
    slot.status
        .modules()
        .iter()
        .any(|module| names.contains(&module.as_str()))
}

/// Connected through the USB cable, where the computer forwards its port to the phone itself.
fn on_usb(slot: &HelperSlot) -> bool {
    slot.status.is_connected()
        && slot
            .addresses
            .iter()
            .any(|address| address.starts_with("127.") || address.starts_with("[::1]"))
}

/// The helper for a purpose: the user's choice while it is paired, else the one that fits. That is
/// the computer on the USB cable for music, shortcuts and AI usage, whichever helper is selected,
/// so a server never takes those pages over.
fn source_index(
    slots: &[HelperSlot],
    sources: &SourceSettings,
    purpose: Purpose,
    selected: usize,
) -> usize {
    let chosen = sources.get(purpose);
    if let Some(index) = slots.iter().position(|slot| slot.id.as_str() == chosen) {
        return index;
    }
    let modules: &[&str] = match purpose {
        Purpose::Library => return library_index(slots, selected),
        Purpose::Music => &["media"],
        Purpose::Shortcuts => &[ACTIONS_MODULE],
        Purpose::Usage => &["claude_usage", "codex_usage", "ai_activity"],
    };
    let find = |test: &dyn Fn(&HelperSlot) -> bool| {
        std::iter::once(selected)
            .chain(0..slots.len())
            .find(|index| slots.get(*index).is_some_and(test))
    };
    find(&|slot| on_usb(slot) && has_module(slot, modules))
        // An older helper on the cable is still the computer meant.
        .or_else(|| find(&|slot| purpose == Purpose::Shortcuts && on_usb(slot)))
        .or_else(|| find(&|slot| has_module(slot, modules)))
        .unwrap_or(selected)
}

/// The name of the computer that runs the Shortcuts tiles, or what is missing.
fn shortcuts_target(slot: Option<&HelperSlot>) -> Result<String, &'static str> {
    match slot {
        Some(slot) if has_module(slot, &[ACTIONS_MODULE]) => {
            if slot.permissions.actions {
                Ok(slot.name.clone())
            } else {
                Err("Pair again with Shortcuts on")
            }
        }
        Some(slot) if on_usb(slot) => Err("Update the PC helper"),
        _ => Err("Connect a PC by USB"),
    }
}

/// The helper the Library page reads: a connected one with the downloads or media library module,
/// else one that sent such values before, else the selected one. The selected helper wins a tie.
fn library_index(slots: &[HelperSlot], selected: usize) -> usize {
    let find = |test: &dyn Fn(&HelperSlot) -> bool| {
        std::iter::once(selected)
            .chain(0..slots.len())
            .find(|index| slots.get(*index).is_some_and(test))
    };
    find(&|slot| {
        let modules = slot.status.modules();
        modules
            .iter()
            .any(|module| module == "downloads" || module == "media_library")
    })
    .or_else(|| find(&|slot| slot.data.has_library()))
    .unwrap_or(selected)
}

fn format_detail(slot: &HelperSlot) -> String {
    match slot.addresses.first() {
        Some(first) if slot.addresses.len() > 1 => {
            format!("{first}  +{}", slot.addresses.len() - 1)
        }
        Some(first) => first.clone(),
        None if slot.credential.is_none() => "Credential missing from secret storage".to_owned(),
        None => "No address yet".to_owned(),
    }
}

fn format_permissions(permissions: Permissions) -> String {
    let mut parts = Vec::new();
    if permissions.view {
        parts.push("view");
    }
    if permissions.media {
        parts.push("media");
    }
    if permissions.actions {
        parts.push("actions");
    }
    if parts.is_empty() {
        "none".to_owned()
    } else {
        parts.join(" · ")
    }
}

/// Pairing status until the paired helpers are loaded.
const LOADING: &str = "Loading paired helpers…";

/// Fills the state with the paired helpers. Reads the credentials from the Keystore, which can be
/// slow, so it runs on the manager's thread.
fn load_helpers(
    store: &PairingStore,
    shared: &Arc<Mutex<ManagerState>>,
) -> Result<(), crate::pairing_store::StoreError> {
    let loaded = store.load()?;
    let mut slots: Vec<HelperSlot> = loaded
        .helpers
        .into_iter()
        .map(HelperSlot::from_stored)
        .collect();
    for id in loaded.missing_credentials {
        if let Ok(ident) = Ident::parse(&id) {
            slots.push(HelperSlot::missing_credential(ident));
        }
    }
    let mut state = lock_state(shared);
    state.selected = loaded
        .selected
        .filter(|id| slots.iter().any(|slot| slot.id.as_str() == id))
        .or_else(|| slots.first().map(|slot| slot.id.as_str().to_owned()));
    state.pairing.status = match slots.len() {
        0 => "No helpers paired".to_owned(),
        1 => "1 helper paired".to_owned(),
        count => format!("{count} helpers paired"),
    };
    state.slots = slots;
    Ok(())
}

/// Owns the background thread; dropping it stops the manager.
pub struct HelperManager {
    handle: ManagerHandle,
    join: Option<std::thread::JoinHandle<()>>,
}

impl HelperManager {
    /// Starts a thread that loads the paired helpers and runs discovery, reconnect and pairing
    /// tasks. The snapshot has no helpers until they are loaded.
    pub fn start(store: Arc<PairingStore>, device_name: String) -> Result<Self, ManagerError> {
        Self::start_inner(store, device_name, true)
    }

    #[cfg(test)]
    pub(crate) fn start_without_discovery(
        store: Arc<PairingStore>,
        device_name: String,
    ) -> Result<Self, ManagerError> {
        let manager = Self::start_inner(store, device_name, false)?;
        while manager.handle.snapshot().pairing_status == LOADING {
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(manager)
    }

    fn start_inner(
        store: Arc<PairingStore>,
        device_name: String,
        enable_discovery: bool,
    ) -> Result<Self, ManagerError> {
        let shared = Arc::new(Mutex::new(ManagerState {
            slots: Vec::new(),
            selected: None,
            sources: SourceSettings::default(),
            pairing: PairingUi {
                status: LOADING.to_owned(),
                busy: false,
            },
            discovered: Vec::new(),
            provisions: VecDeque::new(),
            provision_in_flight: Arc::new(AtomicUsize::new(0)),
            backup: watch::channel(None).0,
            restores: Vec::new(),
        }));
        let (sender, commands) = mpsc::unbounded_channel();
        let handle = ManagerHandle {
            sender,
            shared: Arc::clone(&shared),
        };
        let thread_shared = Arc::clone(&shared);
        let thread_handle = std::thread::Builder::new()
            .name("glance-helpers".to_owned())
            .spawn(move || {
                // Without the list nothing may run: saving a new pairing would overwrite it.
                if let Err(error) = load_helpers(&store, &thread_shared) {
                    crate::logs::record(
                        "pairing",
                        format!("Loading paired helpers failed: {error}"),
                    );
                    eprintln!("Glance: loading paired helpers failed: {error}");
                    let mut state = lock_state(&thread_shared);
                    state.pairing.status = "Helper service unavailable".to_owned();
                    return;
                }
                let runtime = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(1)
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        let message = format!("Helper service failed: {error}");
                        crate::logs::record("pairing", &message);
                        let mut state = lock_state(&thread_shared);
                        state.pairing.status = message;
                        return;
                    }
                };
                runtime.block_on(run_supervisor(
                    thread_shared,
                    store,
                    device_name,
                    enable_discovery,
                    commands,
                ));
            })
            .map_err(ManagerError::Thread)?;
        Ok(Self {
            handle,
            join: Some(thread_handle),
        })
    }

    /// Returns a cloneable handle for UI commands and snapshots.
    pub fn handle(&self) -> ManagerHandle {
        self.handle.clone()
    }
}

impl Drop for HelperManager {
    fn drop(&mut self) {
        let _ = self.handle.sender.send(Command::Shutdown);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn lock_state(shared: &Arc<Mutex<ManagerState>>) -> std::sync::MutexGuard<'_, ManagerState> {
    match shared.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn bump_epoch(epoch: &watch::Sender<u64>) {
    epoch.send_modify(|value| *value = value.wrapping_add(1));
}

/// A helper's connection task and the signal for a manual refresh.
struct WorkerTask {
    abort: AbortHandle,
    refresh: watch::Sender<()>,
}

fn spawn_worker(
    id: &str,
    shared: &Arc<Mutex<ManagerState>>,
    store: &Arc<PairingStore>,
    tasks: &mut BTreeMap<String, WorkerTask>,
    epoch: &watch::Sender<u64>,
) {
    if let Some(old) = tasks.remove(id) {
        old.abort.abort();
    }
    let Ok(ident) = Ident::parse(id) else {
        return;
    };
    let receiver = epoch.subscribe();
    let shared = Arc::clone(shared);
    let store = Arc::clone(store);
    let (refresh, refresh_receiver) = watch::channel(());
    let join = tokio::spawn(run_worker(ident, shared, store, receiver, refresh_receiver));
    tasks.insert(
        id.to_owned(),
        WorkerTask {
            abort: join.abort_handle(),
            refresh,
        },
    );
}

type PairSender = mpsc::UnboundedSender<PairOutcome>;

fn start_pairing<F>(future: F, pair_sender: PairSender)
where
    F: std::future::Future<Output = Result<PairedHelper, ClientError>> + Send + 'static,
{
    tokio::spawn(async move {
        let result = future.await.map_err(|error| client_error_text(&error));
        let _ = pair_sender.send(PairOutcome { result });
    });
}

async fn run_supervisor(
    shared: Arc<Mutex<ManagerState>>,
    store: Arc<PairingStore>,
    device_name: String,
    enable_discovery: bool,
    mut commands: mpsc::UnboundedReceiver<Command>,
) {
    let (epoch, _) = watch::channel(0u64);
    let (pair_sender, mut pair_results) = mpsc::unbounded_channel::<PairOutcome>();
    let (discovery_sender, mut discovery_events) = mpsc::unbounded_channel::<DiscoveryEvent>();
    let mut tasks: BTreeMap<String, WorkerTask> = BTreeMap::new();
    let mut last_refresh: Option<Instant> = None;
    let mut discovery_task: Option<tokio::task::JoinHandle<()>> = if enable_discovery {
        let sender = discovery_sender.clone();
        Some(tokio::spawn(discovery::browse(sender)))
    } else {
        None
    };

    let initial_ids: Vec<String> = {
        let state = lock_state(&shared);
        state
            .slots
            .iter()
            .filter(|slot| slot.credential.is_some())
            .map(|slot| slot.id.as_str().to_owned())
            .collect()
    };
    for id in initial_ids {
        spawn_worker(&id, &shared, &store, &mut tasks, &epoch);
    }

    loop {
        tokio::select! {
            command = commands.recv() => {
                let Some(command) = command else {
                    break;
                };
                match command {
                    Command::Shutdown => break,
                    Command::PairUri(uri) => {
                        handle_pair_uri(&uri, &device_name, &shared, &pair_sender);
                    }
                    Command::PairTyped { address, code } => {
                        handle_pair_typed(&address, &code, &device_name, &shared, &pair_sender);
                    }
                    Command::Reconnect(id) => {
                        let exists = {
                            let mut state = lock_state(&shared);
                            if let Some(slot) = state.slots.iter_mut().find(|slot| slot.id.as_str() == id) {
                                if slot.credential.is_some() {
                                    slot.status = ConnectionState::Offline {
                                        message: "Reconnecting…".to_owned(),
                                    };
                                    true
                                } else {
                                    let message =
                                        format!("Pair {} again to restore its credential", slot.name);
                                    crate::logs::record("pairing", &message);
                                    state.pairing.status = message;
                                    false
                                }
                            } else {
                                false
                            }
                        };
                        if exists {
                            if !tasks.contains_key(&id) {
                                spawn_worker(&id, &shared, &store, &mut tasks, &epoch);
                            }
                            bump_epoch(&epoch);
                        }
                    }
                    Command::Forget(id) => {
                        if let Some(task) = tasks.remove(&id) {
                            task.abort.abort();
                        }
                        {
                            let mut state = lock_state(&shared);
                            if let Some(position) = state.slots.iter().position(|slot| slot.id.as_str() == id) {
                                let removed = state.slots.remove(position);
                                if state.selected.as_deref() == Some(id.as_str()) {
                                    state.selected = state.slots.first().map(|slot| slot.id.as_str().to_owned());
                                }
                                state.discovered.retain(|helper| helper.id != id);
                                state.provisions.retain(|request| request.helper_id != id);
                                state.restores.retain(|offer| offer.helper_id != id);
                                if state.slots.is_empty() {
                                    state.pairing.status = "No helpers paired".to_owned();
                                } else {
                                    state.pairing.status = format!("Forgot {}", removed.name);
                                }
                            }
                        }
                        persist_state(&store, &shared);
                    }
                    Command::CycleServer(delta) => {
                        {
                            let mut state = lock_state(&shared);
                            if !state.slots.is_empty() {
                                let count = state.slots.len() as i32;
                                let current = state
                                    .selected
                                    .as_deref()
                                    .and_then(|id| state.slots.iter().position(|slot| slot.id.as_str() == id))
                                    .unwrap_or(0) as i32;
                                let next = ((current + delta) % count + count) % count;
                                state.selected = Some(state.slots[next as usize].id.as_str().to_owned());
                            }
                        }
                        persist_state(&store, &shared);
                    }
                    Command::SelectServer(id) => {
                        {
                            let mut state = lock_state(&shared);
                            if state.slots.iter().any(|slot| slot.id.as_str() == id) {
                                state.selected = Some(id);
                            }
                        }
                        persist_state(&store, &shared);
                    }
                    Command::NetworkChanged => {
                        bump_epoch(&epoch);
                    }
                    Command::Media(action) => {
                        send_media_action(&shared, &action);
                    }
                    Command::Shortcut(id) => {
                        send_shortcut(&shared, &id);
                    }
                    Command::Sources(sources) => {
                        lock_state(&shared).sources = sources;
                    }
                    Command::RestoreAnswered(id) => {
                        mark_settings_synced(&store, &shared, &id);
                    }
                    Command::Refresh => {
                        if last_refresh.is_some_and(|at| at.elapsed() < REFRESH_COOLDOWN) {
                            continue;
                        }
                        last_refresh = Some(Instant::now());
                        // The selected helper, and the ones behind the other pages.
                        let ids: std::collections::BTreeSet<String> = {
                            let state = lock_state(&shared);
                            let selected = state
                                .selected
                                .as_deref()
                                .and_then(|id| state.slots.iter().position(|slot| slot.id.as_str() == id))
                                .unwrap_or(0);
                            Purpose::ALL
                                .into_iter()
                                .map(|purpose| source_index(&state.slots, &state.sources, purpose, selected))
                                .chain([selected])
                                .filter_map(|index| state.slots.get(index))
                                .map(|slot| slot.id.as_str().to_owned())
                                .collect()
                        };
                        for task in ids.iter().filter_map(|id| tasks.get(id)) {
                            task.refresh.send_replace(());
                        }
                    }
                    Command::Note(message) => {
                        let mut state = lock_state(&shared);
                        if !state.pairing.busy {
                            state.pairing.status = message;
                        }
                    }
                }
            }
            Some(outcome) = pair_results.recv() => {
                match outcome.result {
                    Ok(paired) => {
                        let id = paired.helper.id.as_str().to_owned();
                        let name = paired.helper.name.clone();
                        let slot = HelperSlot::from_paired(paired);
                        {
                            let mut state = lock_state(&shared);
                            if let Some(existing) = state.slots.iter_mut().find(|slot| slot.id.as_str() == id) {
                                *existing = slot;
                            } else {
                                state.slots.push(slot);
                            }
                            state.selected = Some(id.clone());
                            state.pairing.busy = false;
                            state.pairing.status = format!("Paired with {name}");
                        }
                        persist_state(&store, &shared);
                        spawn_worker(&id, &shared, &store, &mut tasks, &epoch);
                    }
                    Err(message) => {
                        crate::logs::record("pairing", &message);
                        let mut state = lock_state(&shared);
                        state.pairing.busy = false;
                        state.pairing.status = message;
                    }
                }
            }
            Some(event) = discovery_events.recv() => {
                handle_discovery_event(event, &shared, &store, &epoch);
            }
            else => break,
        }
    }

    for (_, task) in tasks {
        task.abort.abort();
    }
    if let Some(task) = discovery_task.take() {
        task.abort();
    }
}

/// The helper that acts for a purpose.
fn acting_slot(state: &ManagerState, purpose: Purpose) -> Option<&HelperSlot> {
    let selected = state
        .selected
        .as_deref()
        .and_then(|id| state.slots.iter().position(|slot| slot.id.as_str() == id))
        .unwrap_or(0);
    state.slots.get(source_index(
        &state.slots,
        &state.sources,
        purpose,
        selected,
    ))
}

/// Queues a Shortcuts tile on the live connection of the computer for them, when it granted the
/// permission. Only the tile's id is sent; the computer knows what it means.
fn send_shortcut(shared: &Arc<Mutex<ManagerState>>, id: &str) {
    // Muting is one of the media buttons; every other tile has an action of its own.
    let name = if id == "mute" {
        "media"
    } else {
        ACTIONS_MODULE
    };
    let (Ok(module), Ok(action)) = (Ident::parse(name), Ident::parse(id)) else {
        return;
    };
    let state = lock_state(shared);
    if let Some(slot) = acting_slot(&state, Purpose::Shortcuts)
        && slot.permissions.actions
        && has_module(slot, &[ACTIONS_MODULE])
        && let Some(sender) = &slot.actions
    {
        let _ = sender.send((module, action));
    }
}

/// Queues a media action on the live connection of the helper for music when it
/// granted the media permission.
fn send_media_action(shared: &Arc<Mutex<ManagerState>>, action: &str) {
    let (Ok(module), Ok(action)) = (Ident::parse("media"), Ident::parse(action)) else {
        return;
    };
    let state = lock_state(shared);
    if let Some(slot) = acting_slot(&state, Purpose::Music)
        && slot.permissions.media
        && let Some(sender) = &slot.actions
    {
        let _ = sender.send((module, action));
    }
}

fn handle_pair_uri(
    uri: &str,
    device_name: &str,
    shared: &Arc<Mutex<ManagerState>>,
    pair_sender: &PairSender,
) {
    {
        let mut state = lock_state(shared);
        if state.pairing.busy {
            state.pairing.status = "Already pairing…".to_owned();
            return;
        }
    }
    let offer = match PairingOffer::parse(uri) {
        Ok(offer) => offer,
        Err(_) => {
            let mut state = lock_state(shared);
            state.pairing.busy = false;
            state.pairing.status = "That QR code is not a Glance pairing code".to_owned();
            return;
        }
    };
    {
        let mut state = lock_state(shared);
        state.pairing.busy = true;
        state.pairing.status = "Pairing…".to_owned();
    }
    let device = device_name.to_owned();
    start_pairing(
        async move { pair(&offer, &device).await },
        pair_sender.clone(),
    );
}

fn handle_pair_typed(
    address: &str,
    code: &str,
    device_name: &str,
    shared: &Arc<Mutex<ManagerState>>,
    pair_sender: &PairSender,
) {
    let address = address.trim().to_owned();
    let code = code.trim().to_owned();
    {
        let mut state = lock_state(shared);
        if state.pairing.busy {
            state.pairing.status = "Already pairing…".to_owned();
            return;
        }
        if address.is_empty() || code.is_empty() {
            state.pairing.busy = false;
            state.pairing.status = "Enter the helper address and 12-character code".to_owned();
            return;
        }
        state.pairing.busy = true;
        state.pairing.status = "Pairing…".to_owned();
    }
    let device_name = device_name.to_owned();
    start_pairing(
        async move { pair_typed(&address, &code, &device_name).await },
        pair_sender.clone(),
    );
}

fn handle_discovery_event(
    event: DiscoveryEvent,
    shared: &Arc<Mutex<ManagerState>>,
    store: &PairingStore,
    epoch: &watch::Sender<u64>,
) {
    match event {
        DiscoveryEvent::Resolved(helper) => {
            let mut addresses_changed = false;
            {
                let mut state = lock_state(shared);
                if let Some(existing) = state
                    .discovered
                    .iter_mut()
                    .find(|existing| existing.id == helper.id)
                {
                    if *existing != helper {
                        *existing = helper.clone();
                    }
                } else {
                    state.discovered.push(helper.clone());
                }
                if let Some(slot) = state
                    .slots
                    .iter_mut()
                    .find(|slot| slot.id.as_str() == helper.id && slot.credential.is_some())
                {
                    let merged = merge_addresses(&slot.addresses, &helper.addresses);
                    if merged != slot.addresses {
                        slot.addresses = merged;
                        addresses_changed = true;
                    }
                    if !helper.name.is_empty() && helper.name != slot.name {
                        slot.name = helper.name;
                    }
                }
            }
            if addresses_changed {
                persist_state(store, shared);
                bump_epoch(epoch);
            }
        }
        DiscoveryEvent::Removed { id } => {
            let mut state = lock_state(shared);
            state.discovered.retain(|helper| helper.id != id);
        }
    }
}

fn is_loopback_address(address: &str) -> bool {
    let host = address
        .rsplit_once(':')
        .map_or(address, |(host, _)| host)
        .trim_start_matches('[')
        .trim_end_matches(']');
    host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// Merge freshly discovered addresses into a slot's saved list. Saved
/// loopback addresses (USB via `adb reverse`) are pinned first and never
/// dropped; discovered and other saved addresses fill the remaining room.
fn merge_addresses(saved: &[String], discovered: &[String]) -> Vec<String> {
    let mut merged: Vec<String> = Vec::new();
    for address in saved.iter().filter(|a| is_loopback_address(a)) {
        if !merged.contains(address) {
            merged.push(address.clone());
        }
    }
    let room = MAX_ADDRESSES.saturating_sub(merged.len());
    let mut rest: Vec<String> = Vec::new();
    for address in discovered.iter().chain(saved.iter()) {
        if !merged.contains(address) && !rest.contains(address) {
            rest.push(address.clone());
        }
    }
    rest.truncate(room);
    merged.extend(rest);
    merged
}

/// Lets a helper keep the current settings from now on, and sends them to it.
fn mark_settings_synced(store: &PairingStore, shared: &Arc<Mutex<ManagerState>>, id: &str) {
    {
        let mut state = lock_state(shared);
        let Some(slot) = state.slots.iter_mut().find(|slot| slot.id.as_str() == id) else {
            return;
        };
        slot.settings_synced = true;
    }
    persist_state(store, shared);
    // Wakes the connection, which sends them now that it may.
    lock_state(shared).backup.send_modify(|_| {});
}

/// What to send a helper about the settings: the current ones once it may keep them, else
/// (`Some(None)`) a question for the ones it has. Nothing while they are not known.
fn settings_message(shared: &Arc<Mutex<ManagerState>>, id: &Ident) -> Option<Option<Value>> {
    let state = lock_state(shared);
    let slot = state.slots.iter().find(|slot| &slot.id == id)?;
    let current = state.backup.borrow().clone()?;
    Some(slot.settings_synced.then_some(current))
}

/// Hands kept settings to the UI. An offer repeated after a reconnect replaces the earlier one.
fn queue_restore(shared: &Arc<Mutex<ManagerState>>, id: &Ident, settings: Value, saved_at: u64) {
    let mut state = lock_state(shared);
    let Some(slot) = state.slots.iter().find(|slot| &slot.id == id) else {
        return;
    };
    let offer = RestoreOffer {
        helper_id: id.as_str().to_owned(),
        helper_name: slot.name.clone(),
        saved_at,
        settings,
    };
    state
        .restores
        .retain(|old| old.helper_id != offer.helper_id);
    state.restores.push(offer);
}

fn persist_state(store: &PairingStore, shared: &Arc<Mutex<ManagerState>>) {
    let (stored, selected) = {
        let state = lock_state(shared);
        let stored: Vec<StoredHelper> = state
            .slots
            .iter()
            .filter_map(HelperSlot::to_stored)
            .collect();
        (stored, state.selected.clone())
    };
    if let Err(error) = store.save(&stored, selected.as_deref()) {
        crate::logs::record("pairing", format!("Saving paired helpers failed: {error}"));
        eprintln!("Glance: saving paired helpers failed: {error}");
    }
}

fn client_error_text(error: &ClientError) -> String {
    match error {
        ClientError::Unreachable => "Helper is unreachable".to_owned(),
        ClientError::WrongCertificate => {
            "Wrong certificate — check the helper and scan its QR code again".to_owned()
        }
        ClientError::Refused(RefusedReason::BadPairingCode) => {
            "Pairing code did not match".to_owned()
        }
        ClientError::Refused(RefusedReason::PairingClosed) => {
            "Pairing code is closed or expired".to_owned()
        }
        ClientError::Refused(RefusedReason::BadCredential) => {
            "Phone was revoked on this helper — pair again".to_owned()
        }
        ClientError::Refused(RefusedReason::Version) => {
            "Helper does not support this protocol version".to_owned()
        }
        ClientError::Refused(RefusedReason::Busy) => "Helper is busy — try again".to_owned(),
        ClientError::Refused(_) => "Helper refused the connection".to_owned(),
        ClientError::BadHelperProof => "Helper could not prove the pairing code".to_owned(),
        ClientError::InvalidCode => "Enter the 12-character pairing code".to_owned(),
        ClientError::Protocol => "Helper sent an unexpected message".to_owned(),
    }
}

fn connect_refusal_text(reason: RefusedReason) -> String {
    match reason {
        RefusedReason::Busy => "Helper is busy — retrying".to_owned(),
        RefusedReason::Version => "Helper protocol version is not supported".to_owned(),
        RefusedReason::BadCredential => "Revoked — pair again".to_owned(),
        _ => "Helper refused the connection".to_owned(),
    }
}

fn collect_topics(welcome: &Welcome) -> Vec<Topic> {
    let mut unique = BTreeSet::new();
    for module in &welcome.modules {
        for topic in &module.topics {
            unique.insert(topic.clone());
            if unique.len() >= CLIENT_HELLO_TOPICS {
                break;
            }
        }
        if unique.len() >= CLIENT_HELLO_TOPICS {
            break;
        }
    }
    unique.into_iter().collect()
}

fn slot_paired(shared: &Arc<Mutex<ManagerState>>, id: &Ident) -> Option<PairedHelper> {
    let state = lock_state(shared);
    state
        .slots
        .iter()
        .find(|slot| &slot.id == id)
        .and_then(HelperSlot::to_paired)
}

fn set_status(shared: &Arc<Mutex<ManagerState>>, id: &Ident, status: ConnectionState) {
    let mut state = lock_state(shared);
    if let Some(slot) = state.slots.iter_mut().find(|slot| &slot.id == id) {
        slot.status = status;
    }
}

fn set_actions(
    shared: &Arc<Mutex<ManagerState>>,
    id: &Ident,
    actions: Option<mpsc::UnboundedSender<(Ident, Ident)>>,
) {
    let mut state = lock_state(shared);
    if let Some(slot) = state.slots.iter_mut().find(|slot| &slot.id == id) {
        slot.actions = actions;
    }
}

enum WaitOutcome {
    Elapsed,
    Woke,
    /// Manual refresh: try again now, leaving the backoff as it was.
    Retry,
    Closed,
}

async fn wait_epoch_or_timeout(
    receiver: &mut watch::Receiver<u64>,
    refresh: &mut watch::Receiver<()>,
    duration: Duration,
) -> WaitOutcome {
    tokio::select! {
        Ok(()) = refresh.changed() => WaitOutcome::Retry,
        changed = receiver.changed() => match changed {
            Ok(()) => WaitOutcome::Woke,
            Err(_) => WaitOutcome::Closed,
        },
        _ = sleep(duration) => WaitOutcome::Elapsed,
    }
}

async fn wait_epoch(receiver: &mut watch::Receiver<u64>) -> bool {
    receiver.changed().await.is_ok()
}

async fn run_worker(
    id: Ident,
    shared: Arc<Mutex<ManagerState>>,
    store: Arc<PairingStore>,
    mut epoch: watch::Receiver<u64>,
    mut refresh: watch::Receiver<()>,
) {
    let mut backoff = BACKOFF_START;
    loop {
        let Some(paired) = slot_paired(&shared, &id) else {
            if !wait_epoch(&mut epoch).await {
                return;
            }
            continue;
        };
        set_status(
            &shared,
            &id,
            ConnectionState::Offline {
                message: "Connecting…".to_owned(),
            },
        );
        let mut connection = match connect(&paired).await {
            Ok(connection) => connection,
            Err(error) => {
                match error {
                    ClientError::WrongCertificate => {
                        set_status(&shared, &id, ConnectionState::CertificateChanged);
                        if !wait_epoch(&mut epoch).await {
                            return;
                        }
                        backoff = BACKOFF_START;
                        continue;
                    }
                    ClientError::Refused(RefusedReason::BadCredential) => {
                        set_status(&shared, &id, ConnectionState::Revoked);
                        if !wait_epoch(&mut epoch).await {
                            return;
                        }
                        backoff = BACKOFF_START;
                        continue;
                    }
                    ClientError::Refused(reason) => {
                        set_status(
                            &shared,
                            &id,
                            ConnectionState::Offline {
                                message: connect_refusal_text(reason),
                            },
                        );
                    }
                    _ => {
                        set_status(
                            &shared,
                            &id,
                            ConnectionState::Offline {
                                message: "Unreachable — retrying".to_owned(),
                            },
                        );
                    }
                }
                // A press made while this attempt was running is already served.
                refresh.mark_unchanged();
                match wait_epoch_or_timeout(&mut epoch, &mut refresh, backoff).await {
                    WaitOutcome::Elapsed => {
                        backoff = (backoff * 2).min(BACKOFF_MAX);
                    }
                    WaitOutcome::Woke => backoff = BACKOFF_START,
                    WaitOutcome::Retry => {}
                    WaitOutcome::Closed => return,
                }
                continue;
            }
        };

        backoff = BACKOFF_START;
        let welcome = connection.welcome.clone();
        {
            let mut state = lock_state(&shared);
            if let Some(slot) = state.slots.iter_mut().find(|slot| slot.id == id) {
                slot.status = ConnectionState::Connected {
                    protocol: welcome.protocol,
                    version: welcome.helper.version.clone(),
                    modules: welcome
                        .modules
                        .iter()
                        .map(|module| module.id.as_str().to_owned())
                        .collect(),
                };
                slot.name = welcome.helper.name.clone();
                slot.version = welcome.helper.version.clone();
                slot.permissions = welcome.permissions;
            }
        }
        persist_state(&store, &shared);

        let topics = collect_topics(&welcome);
        if !topics.is_empty() && connection.subscribe(&topics).await.is_err() {
            set_status(
                &shared,
                &id,
                ConnectionState::Offline {
                    message: "Reconnecting…".to_owned(),
                },
            );
            match wait_epoch_or_timeout(&mut epoch, &mut refresh, backoff).await {
                WaitOutcome::Closed => return,
                WaitOutcome::Woke | WaitOutcome::Retry | WaitOutcome::Elapsed => {
                    backoff = (backoff * 2).min(BACKOFF_MAX);
                    continue;
                }
            }
        }

        let (action_sender, mut action_receiver) = mpsc::unbounded_channel::<(Ident, Ident)>();
        let (answer_sender, mut answer_receiver) = mpsc::unbounded_channel::<ProvisionAnswer>();
        set_actions(&shared, &id, Some(action_sender));
        let device = crate::platform::device_model();
        let mut backup = lock_state(&shared).backup.subscribe();
        // Sent once at the start of every connection, then whenever they change.
        backup.mark_changed();
        let mut terminal = false;
        let mut reconnect_now = false;
        loop {
            tokio::select! {
                Some((module, action)) = action_receiver.recv() => {
                    // A missing clock sample only drops this press; a send failure ends the connection.
                    if let Err(ClientError::Unreachable) = connection.command(&module, &action).await {
                        break;
                    }
                }
                Some((provision_id, result)) = answer_receiver.recv() => {
                    let reply = result.as_ref().map(|_| ()).map_err(String::as_str);
                    if let Err(ClientError::Unreachable) = connection.provision_result(provision_id, reply).await {
                        break;
                    }
                }
                Ok(()) = backup.changed() => {
                    if let Some(message) = settings_message(&shared, &id)
                        && let Err(ClientError::Unreachable) =
                            connection.settings_backup(&device, message).await
                    {
                        break;
                    }
                }
                message = connection.next() => {
                    match message {
                        Ok(Some(ServerMessage::SettingsOffer { settings, saved_at })) => {
                            match settings {
                                Some(settings) => queue_restore(&shared, &id, settings, saved_at),
                                None => mark_settings_synced(&store, &shared, id.as_str()),
                            }
                        }
                        Ok(Some(message @ ServerMessage::Provision { .. })) => {
                            if let Ok(event) = ProvisionEvent::from_message(message)
                                && let Some((provision_id, reason)) =
                                    enqueue_provision(&shared, &id, &answer_sender, event)
                                && let Err(ClientError::Unreachable) =
                                    connection.provision_result(provision_id, Err(reason)).await
                            {
                                break;
                            }
                        }
                        Ok(Some(ServerMessage::Update { topic, value, age_ms, ttl_ms })) => {
                            let now = Instant::now();
                            let mut state = lock_state(&shared);
                            if let Some(slot) = state.slots.iter_mut().find(|slot| slot.id == id) {
                                slot.data.apply_update(topic.as_str(), &value, age_ms, ttl_ms, now);
                            }
                        }
                        Ok(Some(ServerMessage::Refused { reason })) => {
                            if reason == RefusedReason::BadCredential {
                                set_status(&shared, &id, ConnectionState::Revoked);
                                terminal = true;
                            } else {
                                set_status(
                                    &shared,
                                    &id,
                                    ConnectionState::Offline {
                                        message: connect_refusal_text(reason),
                                    },
                                );
                            }
                            break;
                        }
                        Ok(Some(_)) => {}
                        Ok(None) => break,
                        Err(ClientError::WrongCertificate) => {
                            set_status(&shared, &id, ConnectionState::CertificateChanged);
                            terminal = true;
                            break;
                        }
                        Err(_) => break,
                    }
                }
                Ok(()) = refresh.changed() => {
                    // The helper answers a subscribe with its latest value for every topic.
                    if !topics.is_empty() && connection.subscribe(&topics).await.is_err() {
                        break;
                    }
                }
                changed = epoch.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    reconnect_now = true;
                    break;
                }
            }
        }

        set_actions(&shared, &id, None);
        if terminal {
            if !wait_epoch(&mut epoch).await {
                return;
            }
            backoff = BACKOFF_START;
            continue;
        }
        if reconnect_now {
            backoff = BACKOFF_START;
            continue;
        }
        set_status(
            &shared,
            &id,
            ConnectionState::Offline {
                message: "Reconnecting…".to_owned(),
            },
        );
        match wait_epoch_or_timeout(&mut epoch, &mut refresh, backoff).await {
            WaitOutcome::Elapsed => backoff = (backoff * 2).min(BACKOFF_MAX),
            WaitOutcome::Woke => backoff = BACKOFF_START,
            WaitOutcome::Retry => {}
            WaitOutcome::Closed => return,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn provision_event(item: ProvisionKind, value: &str) -> ProvisionEvent {
        ProvisionEvent {
            id: 9,
            schema: PROVISION_SCHEMA,
            item,
            name: None,
            value: glance_client::SecretText::new(value.to_owned()),
            replace: false,
            requires_confirmation: true,
        }
    }

    #[test]
    fn triage_declines_unknown_invalid_and_extra_provisions() {
        let good = provision_event(ProvisionKind::GithubToken, "ghp_x");
        assert_eq!(triage_provision(&good, 0), Triage::Enqueue);
        assert_eq!(
            triage_provision(&good, MAX_PENDING_PROVISIONS - 1),
            Triage::Enqueue
        );
        assert_eq!(
            triage_provision(&good, MAX_PENDING_PROVISIONS),
            Triage::Reject("busy")
        );
        let unknown = provision_event(ProvisionKind::Unknown, "x");
        assert_eq!(
            triage_provision(&unknown, 0),
            Triage::Reject("unsupported item")
        );
        let empty = provision_event(ProvisionKind::GithubToken, "");
        assert_eq!(
            triage_provision(&empty, 0),
            Triage::Reject("unsupported item")
        );
        let bad_caldav = provision_event(
            ProvisionKind::Caldav {
                server: String::new(),
                username: "me".to_owned(),
            },
            "pw",
        );
        assert_eq!(
            triage_provision(&bad_caldav, 0),
            Triage::Reject("unsupported item")
        );
        let mut future = provision_event(ProvisionKind::GithubToken, "x");
        future.schema = PROVISION_SCHEMA + 1;
        assert_eq!(
            triage_provision(&future, 0),
            Triage::Reject("unsupported item")
        );
    }

    #[test]
    fn provisions_queue_up_to_the_limit_and_free_their_slot_when_answered() {
        let shared = Arc::new(Mutex::new(ManagerState {
            slots: Vec::new(),
            selected: None,
            sources: SourceSettings::default(),
            pairing: PairingUi {
                status: String::new(),
                busy: false,
            },
            discovered: Vec::new(),
            provisions: VecDeque::new(),
            provision_in_flight: Arc::new(AtomicUsize::new(0)),
            backup: watch::channel(None).0,
            restores: Vec::new(),
        }));
        let helper = Ident::parse("pc").unwrap();
        let (answers, mut received) = mpsc::unbounded_channel::<ProvisionAnswer>();
        for index in 0..MAX_PENDING_PROVISIONS {
            let mut event = provision_event(ProvisionKind::GithubToken, "ghp_x");
            event.id = index as u64;
            assert_eq!(enqueue_provision(&shared, &helper, &answers, event), None);
        }
        let extra = provision_event(ProvisionKind::GithubToken, "ghp_x");
        assert_eq!(
            enqueue_provision(&shared, &helper, &answers, extra.clone()),
            Some((9, "busy"))
        );
        let handle_queue: Vec<ProvisionRequest> =
            lock_state(&shared).provisions.drain(..).collect();
        assert_eq!(handle_queue.len(), MAX_PENDING_PROVISIONS);
        assert_eq!(handle_queue[0].helper_name, "pc");
        // Still pending until answered, even after the UI took them.
        assert_eq!(
            enqueue_provision(&shared, &helper, &answers, extra.clone()),
            Some((9, "busy"))
        );
        let mut requests = handle_queue.into_iter();
        let first = requests.next().unwrap();
        assert!(first.reply.is_open());
        first.reply.answer(Err("declined by user"));
        assert_eq!(
            received.try_recv().unwrap(),
            (0, Err("declined by user".to_owned()))
        );
        assert_eq!(enqueue_provision(&shared, &helper, &answers, extra), None);
        // Dropping a request unanswered also frees its slot.
        drop(requests);
        assert_eq!(
            lock_state(&shared)
                .provision_in_flight
                .load(Ordering::Relaxed),
            1
        );
        drop(received);
        let leftover: Vec<ProvisionRequest> = lock_state(&shared).provisions.drain(..).collect();
        assert!(leftover.iter().all(|request| !request.reply.is_open()));
    }

    #[test]
    fn merge_addresses_never_drops_saved_loopback() {
        let saved = vec!["127.0.0.1:7878".to_owned(), "10.0.0.9:7878".to_owned()];
        let discovered: Vec<String> = (0..12).map(|i| format!("192.168.1.{i}:7878")).collect();
        let merged = merge_addresses(&saved, &discovered);
        assert_eq!(merged.len(), MAX_ADDRESSES);
        assert_eq!(merged[0], "127.0.0.1:7878");
        assert_eq!(merged[1], "192.168.1.0:7878");
        assert!(is_loopback_address("[::1]:7878"));
        assert!(!is_loopback_address("10.0.0.9:7878"));
    }
    use crate::secret_store::PlainFileSecretStore;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration as StdDuration;

    static COUNTER: AtomicUsize = AtomicUsize::new(1);

    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new() -> Self {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir()
                .join(format!("glance-manager-test-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn store(dir: &TempDir) -> Arc<PairingStore> {
        Arc::new(PairingStore::new(
            &dir.0,
            Box::new(PlainFileSecretStore::new(dir.0.join("secrets.json"))),
        ))
    }

    #[test]
    fn manager_starts_standalone_without_helpers_and_no_network_folder() {
        let dir = TempDir::new();
        let manager =
            HelperManager::start_without_discovery(store(&dir), "Test phone".to_owned()).unwrap();
        let snapshot = manager.handle().snapshot();
        assert!(snapshot.helpers.is_empty());
        assert!(!snapshot.server.has_helper);
        assert_eq!(snapshot.pairing_status, "No helpers paired");
        assert!(snapshot.alerts.is_empty());
        assert!(snapshot.home_alert.is_empty());
    }

    #[test]
    fn manager_accepts_pairing_commands_even_without_helper() {
        let dir = TempDir::new();
        let manager =
            HelperManager::start_without_discovery(store(&dir), "Test phone".to_owned()).unwrap();
        let handle = manager.handle();
        assert!(handle.pair_uri("not-a-pair-uri"));
        wait_until(|| handle.snapshot().pairing_status.contains("not a Glance"));
        assert!(!handle.snapshot().pairing_busy);
        assert!(handle.pair_typed("", ""));
        wait_until(|| {
            handle
                .snapshot()
                .pairing_status
                .contains("Enter the helper address")
        });
    }

    #[test]
    fn stored_helper_is_loaded_as_offline_and_missing_credentials_are_visible() {
        let dir = TempDir::new();
        let secret = dir.0.join("secrets.json");
        let pairing_store = Arc::new(PairingStore::new(
            &dir.0,
            Box::new(PlainFileSecretStore::new(&secret)),
        ));
        let helper = StoredHelper {
            id: Ident::parse("h0123456789abcdef").unwrap(),
            name: "Test helper".to_owned(),
            version: "0.1.0".to_owned(),
            fingerprint: [1; 32],
            addresses: vec!["192.0.2.10:47800".to_owned()],
            permissions: Permissions {
                view: true,
                media: true,
                actions: false,
            },
            credential: Secret::from_bytes([9; 32]),
            settings_synced: true,
        };
        pairing_store
            .save(&[helper], Some("h0123456789abcdef"))
            .unwrap();
        let manager =
            HelperManager::start_without_discovery(pairing_store, "Test phone".to_owned()).unwrap();
        let snapshot = manager.handle().snapshot();
        assert_eq!(snapshot.helpers.len(), 1);
        assert_eq!(snapshot.helpers[0].name, "Test helper");
        assert!(snapshot.helpers[0].permissions.contains("media"));
        assert_eq!(snapshot.selected.as_deref(), Some("h0123456789abcdef"));
        drop(manager);

        std::fs::remove_file(&secret).unwrap();
        let pairing_store = store(&dir);
        let manager =
            HelperManager::start_without_discovery(pairing_store, "Test phone".to_owned()).unwrap();
        let snapshot = manager.handle().snapshot();
        assert_eq!(snapshot.helpers.len(), 1);
        assert!(snapshot.helpers[0].status.contains("Credential missing"));
        assert!(!snapshot.helpers[0].connected);
    }

    #[test]
    fn slots_convert_between_stored_paired_and_missing_credentials() {
        let mut saved = stored("h0123456789abcdef", "First");
        saved.addresses = vec!["192.0.2.10:47800".to_owned(), "192.0.2.11:47800".to_owned()];
        saved.permissions = Permissions {
            view: true,
            media: false,
            actions: true,
        };
        let slot = HelperSlot::from_stored(saved.clone());
        assert!(slot.credential.is_some());
        assert_eq!(format_detail(&slot), "192.0.2.10:47800  +1");
        assert_eq!(
            format_permissions(slot.permissions),
            "view \u{00b7} actions"
        );
        let round = slot.to_stored().unwrap();
        assert_eq!(round.id, saved.id);
        assert_eq!(round.addresses, saved.addresses);
        let paired = slot.to_paired().unwrap();
        assert_eq!(paired.helper.name, "First");
        assert_eq!(paired.permissions, saved.permissions);
        assert_eq!(paired.addresses.len(), 2);

        let single = HelperSlot::from_stored(stored("hfedcba9876543210", "Second"));
        assert_eq!(format_detail(&single), "No address yet");

        let missing = HelperSlot::missing_credential(Ident::parse("hfedcba9876543210").unwrap());
        assert!(missing.credential.is_none());
        assert_eq!(missing.status, ConnectionState::CredentialMissing);
        assert_eq!(
            format_detail(&missing),
            "Credential missing from secret storage"
        );
        assert!(missing.to_stored().is_none());
        assert!(missing.to_paired().is_none());
        assert_eq!(format_permissions(Permissions::default()), "none");

        let from_paired = HelperSlot::from_paired(PairedHelper {
            helper: HelperInfo {
                id: Ident::parse("h0123456789abcdef").unwrap(),
                name: "Paired".to_owned(),
                version: "2.0".to_owned(),
            },
            fingerprint: [4; 32],
            addresses: vec!["127.0.0.1:47800".to_owned()],
            credential: Secret::from_bytes([5; 32]),
            permissions: Permissions {
                view: true,
                media: true,
                actions: false,
            },
        });
        assert_eq!(from_paired.version, "2.0");
        assert_eq!(
            from_paired.status,
            ConnectionState::Offline {
                message: "Connecting…".to_owned()
            }
        );
    }

    #[test]
    fn errors_topics_and_loopback_helpers_are_mapped() {
        assert_eq!(
            client_error_text(&ClientError::Unreachable),
            "Helper is unreachable"
        );
        assert_eq!(
            client_error_text(&ClientError::WrongCertificate),
            "Wrong certificate — check the helper and scan its QR code again"
        );
        assert_eq!(
            client_error_text(&ClientError::Refused(RefusedReason::BadPairingCode)),
            "Pairing code did not match"
        );
        assert_eq!(
            client_error_text(&ClientError::Refused(RefusedReason::PairingClosed)),
            "Pairing code is closed or expired"
        );
        assert_eq!(
            client_error_text(&ClientError::Refused(RefusedReason::BadCredential)),
            "Phone was revoked on this helper — pair again"
        );
        assert_eq!(
            client_error_text(&ClientError::Refused(RefusedReason::Version)),
            "Helper does not support this protocol version"
        );
        assert_eq!(
            client_error_text(&ClientError::Refused(RefusedReason::Busy)),
            "Helper is busy — try again"
        );
        assert_eq!(
            client_error_text(&ClientError::BadHelperProof),
            "Helper could not prove the pairing code"
        );
        assert_eq!(
            client_error_text(&ClientError::InvalidCode),
            "Enter the 12-character pairing code"
        );
        assert_eq!(
            client_error_text(&ClientError::Protocol),
            "Helper sent an unexpected message"
        );

        assert_eq!(
            connect_refusal_text(RefusedReason::Busy),
            "Helper is busy — retrying"
        );
        assert_eq!(
            connect_refusal_text(RefusedReason::Version),
            "Helper protocol version is not supported"
        );
        assert_eq!(
            connect_refusal_text(RefusedReason::BadCredential),
            "Revoked — pair again"
        );
        assert_eq!(
            connect_refusal_text(RefusedReason::PairingClosed),
            "Helper refused the connection"
        );

        assert!(is_loopback_address("127.0.0.1:47800"));
        assert!(is_loopback_address("localhost:47800"));
        assert!(is_loopback_address("[::1]:47800"));
        assert!(!is_loopback_address("192.0.2.10:47800"));

        let topic = |text: &str| Topic::parse(text).unwrap();
        let module = |topics: Vec<Topic>| glance_protocol::Module {
            id: Ident::parse("m").unwrap(),
            topics,
            actions: Vec::new(),
        };
        let welcome = Welcome {
            protocol: 1,
            clock_ms: 0,
            helper: HelperInfo {
                id: Ident::parse("h0123456789abcdef").unwrap(),
                name: "Helper".to_owned(),
                version: "1".to_owned(),
            },
            modules: vec![
                module(vec![topic("media"), topic("system")]),
                module(vec![topic("media"), topic("docker")]),
            ],
            permissions: Permissions::default(),
            settings_backup: false,
        };
        assert_eq!(
            collect_topics(&welcome),
            vec![topic("docker"), topic("media"), topic("system")]
        );

        let many: Vec<Topic> = (0..70).map(|index| topic(&format!("t{index}"))).collect();
        let welcome = Welcome {
            modules: vec![module(many)],
            ..welcome
        };
        assert_eq!(collect_topics(&welcome).len(), CLIENT_HELLO_TOPICS);
    }

    fn stored(id: &str, name: &str) -> StoredHelper {
        StoredHelper {
            id: Ident::parse(id).unwrap(),
            name: name.to_owned(),
            version: "0.1.0".to_owned(),
            fingerprint: [1; 32],
            addresses: Vec::new(),
            permissions: Permissions::default(),
            credential: Secret::from_bytes([9; 32]),
            settings_synced: true,
        }
    }

    #[test]
    fn library_reads_the_helper_that_has_the_media_modules() {
        let mut slots = vec![
            HelperSlot::from_stored(stored("h0123456789abcdef", "PC")),
            HelperSlot::from_stored(stored("hfedcba9876543210", "Server")),
        ];
        let connected = |modules: &[&str]| ConnectionState::Connected {
            version: "0.1.0".to_owned(),
            protocol: 1,
            modules: modules.iter().map(|module| (*module).to_owned()).collect(),
        };
        assert_eq!(library_index(&[], 0), 0);
        assert_eq!(library_index(&slots, 0), 0);
        slots[0].status = connected(&["media", "system"]);
        slots[1].status = connected(&["system", "media_library"]);
        assert_eq!(library_index(&slots, 0), 1);
        // Two helpers have it: the selected one is used.
        slots[0].status = connected(&["downloads"]);
        assert_eq!(library_index(&slots, 0), 0);
        assert_eq!(library_index(&slots, 1), 1);
        // The server dropped off: its last values say it is still the one to show.
        slots[0].status = connected(&["media"]);
        slots[1].status = ConnectionState::Offline {
            message: "Reconnecting…".to_owned(),
        };
        slots[1].data.apply_update(
            "upcoming",
            &serde_json::json!({"items": []}),
            0,
            90_000,
            Instant::now(),
        );
        assert_eq!(library_index(&slots, 0), 1);
    }

    #[test]
    fn pc_pages_follow_the_cable_unless_a_computer_is_chosen() {
        let mut slots = vec![
            HelperSlot::from_stored(stored("h0123456789abcdef", "Server")),
            HelperSlot::from_stored(stored("hfedcba9876543210", "Desk")),
            HelperSlot::from_stored(stored("h1111111111111111", "Laptop")),
        ];
        let connected = |modules: &[&str]| ConnectionState::Connected {
            version: "0.1.0".to_owned(),
            protocol: 1,
            modules: modules.iter().map(|module| (*module).to_owned()).collect(),
        };
        slots[0].addresses = vec!["192.0.2.1:47800".to_owned()];
        slots[1].addresses = vec!["127.0.0.1:47801".to_owned()];
        slots[2].addresses = vec!["127.0.0.1:47801".to_owned()];
        slots[0].status = connected(&["system", "downloads", "claude_usage"]);
        let mut sources = SourceSettings::default();
        let pick = |slots: &[HelperSlot], sources: &SourceSettings| {
            Purpose::ALL.map(|purpose| source_index(slots, sources, purpose, 0))
        };
        // Only the server is there.
        assert_eq!(pick(&slots, &sources), [0, 0, 0, 0]);
        assert_eq!(shortcuts_target(slots.first()), Err("Connect a PC by USB"));

        // The cable is in the laptop; the server stays selected.
        slots[2].status = connected(&["media", "actions", "claude_usage"]);
        assert_eq!(pick(&slots, &sources), [2, 2, 2, 0]);
        assert!(shortcuts_target(slots.get(2)).is_err(), "not allowed yet");
        slots[2].permissions.actions = true;
        assert_eq!(shortcuts_target(slots.get(2)), Ok("Laptop".to_owned()));

        // An older helper without shortcuts asks for an update.
        slots[2].status = connected(&["media"]);
        assert_eq!(pick(&slots, &sources)[1], 2);
        assert_eq!(shortcuts_target(slots.get(2)), Err("Update the PC helper"));

        // A choice wins, also while that computer is away; a forgotten one does not.
        sources.music = "hfedcba9876543210".to_owned();
        sources.usage = "gone".to_owned();
        assert_eq!(pick(&slots, &sources), [1, 2, 0, 0]);
        assert_eq!(source_index(&[], &sources, Purpose::Music, 0), 0);
    }

    #[test]
    fn picker_cycles_between_helpers_and_forget_persists() {
        let dir = TempDir::new();
        let pairing_store = store(&dir);
        pairing_store
            .save(
                &[
                    stored("h0123456789abcdef", "First"),
                    stored("hfedcba9876543210", "Second"),
                ],
                Some("h0123456789abcdef"),
            )
            .unwrap();
        let manager = HelperManager::start_without_discovery(
            Arc::clone(&pairing_store),
            "Test phone".to_owned(),
        )
        .unwrap();
        let handle = manager.handle();
        assert_eq!(
            handle.snapshot().selected.as_deref(),
            Some("h0123456789abcdef")
        );

        assert!(handle.cycle_server(1));
        wait_until(|| handle.snapshot().selected.as_deref() == Some("hfedcba9876543210"));
        // The choice is saved just after the snapshot changes.
        wait_until(|| {
            pairing_store.load().unwrap().selected.as_deref() == Some("hfedcba9876543210")
        });

        assert!(handle.cycle_server(1));
        wait_until(|| handle.snapshot().selected.as_deref() == Some("h0123456789abcdef"));

        assert!(handle.forget("h0123456789abcdef"));
        wait_until(|| handle.snapshot().helpers.len() == 1);
        wait_until(|| pairing_store.load().unwrap().helpers.len() == 1);
        let loaded = pairing_store.load().unwrap();
        assert_eq!(loaded.helpers.len(), 1);
        assert_eq!(loaded.helpers[0].name, "Second");
        assert_eq!(loaded.selected.as_deref(), Some("hfedcba9876543210"));
        assert_eq!(handle.snapshot().pairing_status, "Forgot First");
    }

    #[test]
    fn refresh_retries_an_unreachable_helper_once_however_often_it_is_pressed() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let attempts = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&attempts);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                drop(stream);
                counter.fetch_add(1, Ordering::SeqCst);
            }
        });
        let dir = TempDir::new();
        let pairing_store = store(&dir);
        let mut helper = stored("h0123456789abcdef", "Offline");
        helper.addresses = vec![address];
        pairing_store
            .save(&[helper], Some("h0123456789abcdef"))
            .unwrap();
        let manager =
            HelperManager::start_without_discovery(pairing_store, "Test phone".to_owned()).unwrap();
        let handle = manager.handle();

        // Attempts run at 0, 1 and 3 seconds, so the next is 4 seconds away.
        let start = std::time::Instant::now();
        while attempts.load(Ordering::SeqCst) < 3 {
            assert!(start.elapsed() < StdDuration::from_secs(10));
            std::thread::sleep(StdDuration::from_millis(10));
        }
        std::thread::sleep(StdDuration::from_millis(300));
        let pressed = std::time::Instant::now();
        for _ in 0..20 {
            assert!(handle.refresh());
        }
        wait_until(|| attempts.load(Ordering::SeqCst) == 4);
        assert!(pressed.elapsed() < StdDuration::from_secs(2));
        for _ in 0..20 {
            assert!(handle.refresh());
            std::thread::sleep(StdDuration::from_millis(20));
        }
        assert_eq!(attempts.load(Ordering::SeqCst), 4);
    }

    /// Publishes once each time it becomes wanted, then stays quiet.
    struct OnceModule;

    impl glance_helper_core::Module for OnceModule {
        fn info(&self) -> glance_protocol::Module {
            glance_protocol::Module {
                id: Ident::parse("test").unwrap(),
                topics: vec![Topic::parse("system").unwrap()],
                actions: Vec::new(),
            }
        }

        fn action_permission(&self) -> glance_helper_core::ActionPermission {
            glance_helper_core::ActionPermission::Actions
        }

        fn run(
            &self,
            ctx: glance_helper_core::ModuleContext,
        ) -> glance_helper_core::BoxFuture<'_, ()> {
            Box::pin(async move {
                let topic = Topic::parse("system").unwrap();
                ctx.wanted(&topic).await;
                ctx.publish(&topic, serde_json::json!({}), StdDuration::from_secs(600));
                std::future::pending::<()>().await;
            })
        }
    }

    #[test]
    fn refresh_asks_a_connected_helper_again_without_reconnecting() {
        let dir = TempDir::new();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let config = glance_helper_core::HelperConfig {
            data_dir: dir.0.join("helper"),
            name: "Test helper".to_owned(),
            version: "0.1.0".to_owned(),
            listen: vec!["127.0.0.1:0".parse().unwrap()],
            max_signed_in: 4,
            max_pending: 4,
            max_pending_per_peer: 4,
            announce: false,
        };
        let helper = runtime
            .block_on(glance_helper_core::Helper::start(
                config,
                vec![Box::new(OnceModule)],
            ))
            .unwrap();
        let address = helper.local_addrs()[0].to_string();
        let pairing = helper
            .open_pairing(
                Permissions {
                    view: true,
                    media: false,
                    actions: false,
                },
                vec![address.clone()],
            )
            .unwrap();
        let manager =
            HelperManager::start_without_discovery(store(&dir), "Test phone".to_owned()).unwrap();
        let handle = manager.handle();
        assert!(handle.pair_typed(address, pairing.offer().code.display()));

        let has_system = || {
            lock_state(&handle.shared)
                .slots
                .first()
                .is_some_and(|slot| slot.data.system().is_some())
        };
        wait_until(has_system);
        let actions = lock_state(&handle.shared).slots[0].actions.clone().unwrap();

        // Forget the figures: only the helper sending them again brings them back.
        lock_state(&handle.shared).slots[0].data = ServerData::default();
        assert!(handle.refresh());
        wait_until(has_system);
        let state = lock_state(&handle.shared);
        assert!(state.slots[0].status.is_connected());
        assert!(
            state.slots[0]
                .actions
                .as_ref()
                .is_some_and(|sender| sender.same_channel(&actions))
        );
        drop(state);
        drop(manager);
        runtime.block_on(helper.shutdown());
    }

    #[test]
    fn a_reinstalled_app_gets_its_settings_back_from_the_helper() {
        let dir = TempDir::new();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let config = glance_helper_core::HelperConfig {
            data_dir: dir.0.join("helper"),
            name: "Test helper".to_owned(),
            version: "0.1.0".to_owned(),
            listen: vec!["127.0.0.1:0".parse().unwrap()],
            max_signed_in: 4,
            max_pending: 4,
            max_pending_per_peer: 4,
            announce: false,
        };
        let helper = runtime
            .block_on(glance_helper_core::Helper::start(config, Vec::new()))
            .unwrap();
        let address = helper.local_addrs()[0].to_string();
        let install = |name: &str| {
            let secrets = crate::secret_store::default_secret_store(&dir.0.join(name));
            let store = Arc::new(PairingStore::new(dir.0.join(name), secrets));
            let manager =
                HelperManager::start_without_discovery(store, "Glance".to_owned()).unwrap();
            let pairing = helper
                .open_pairing(Permissions::default(), vec![address.clone()])
                .unwrap();
            assert!(
                manager
                    .handle()
                    .pair_typed(address.clone(), pairing.offer().code.display())
            );
            // The code closes when the pairing handle goes.
            (manager, pairing)
        };
        let synced = |handle: &ManagerHandle| {
            lock_state(&handle.shared)
                .slots
                .first()
                .is_some_and(|slot| slot.settings_synced)
        };
        let kept = || {
            let files = std::fs::read_dir(dir.0.join("helper/phone-settings"));
            files.map_or_else(
                |_| String::new(),
                |files| {
                    files
                        .flatten()
                        .filter_map(|file| std::fs::read_to_string(file.path()).ok())
                        .collect()
                },
            )
        };

        // A first pairing finds nothing, keeps the settings and follows their changes.
        let (first, _first_code) = install("first");
        first
            .handle()
            .set_backup(serde_json::json!({"theme": "day"}));
        wait_until(|| synced(&first.handle()) && kept().contains("day"));
        assert!(first.handle().take_restores().is_empty());
        first
            .handle()
            .set_backup(serde_json::json!({"theme": "dusk"}));
        wait_until(|| kept().contains("dusk"));
        drop(first);
        wait_until(|| helper.status().connected_phones == 0);

        // The app is installed again: the defaults must not replace what was kept.
        let (second, _second_code) = install("second");
        let handle = second.handle();
        handle.set_backup(serde_json::json!({"theme": "auto"}));
        let offers = std::cell::RefCell::new(Vec::new());
        wait_until(|| {
            offers.borrow_mut().extend(handle.take_restores());
            !offers.borrow().is_empty()
        });
        let offer = offers.borrow()[0].clone();
        assert_eq!(offer.settings, serde_json::json!({"theme": "dusk"}));
        assert_eq!(offer.helper_name, "Test helper");
        assert!(!synced(&handle) && !kept().contains("auto"));

        handle.set_backup(serde_json::json!({"theme": "night"}));
        assert!(handle.restore_answered(offer.helper_id));
        wait_until(|| synced(&handle) && kept().contains("night"));
        drop(second);
        runtime.block_on(helper.shutdown());
    }

    #[track_caller]
    fn wait_until<F: Fn() -> bool>(predicate: F) {
        let start = std::time::Instant::now();
        while !predicate() {
            assert!(
                start.elapsed() < StdDuration::from_secs(3),
                "condition timed out"
            );
            std::thread::sleep(StdDuration::from_millis(10));
        }
    }
}
