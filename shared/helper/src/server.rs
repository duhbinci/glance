//! TLS WebSocket server, connection limits, authentication and update delivery.

use std::collections::{BTreeMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::{FutureExt, SinkExt, StreamExt};
use glance_protocol::{
    COMMAND_LIFETIME_MS, ClientMessage, DEADLINE_SLACK_MS, Ident, MAX_CLIENT_BYTES, Permissions,
    RefusedReason, Secret, ServerMessage, Topic, decode_client, encode_clock, encode_server,
    negotiate,
};
use thiserror::Error;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::{WebSocketStream, accept_async_with_config};

use crate::module::{Hub, HubError, Module, ModuleContext};
use crate::pairing::{PairFailure, PairingHandle, PairingManager, PairingOpenError};
use crate::state::{HelperIdentity, MAX_PHONES, StateError, Store, StoredPhone};

/// Default number of signed-in connections.
pub const DEFAULT_MAX_SIGNED_IN: usize = 32;
/// Default number of not-yet-signed-in connections.
pub const DEFAULT_MAX_PENDING: usize = 32;
/// Default number of not-yet-signed-in connections per peer address.
pub const DEFAULT_MAX_PENDING_PER_PEER: usize = 4;

const HANDSHAKE_LIMIT: Duration = Duration::from_secs(5);
const SEND_LIMIT: Duration = Duration::from_secs(10);
const PING_INTERVAL: Duration = Duration::from_secs(10);
const IDLE_LIMIT: Duration = Duration::from_secs(25);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_RUNNING_COMMANDS: usize = 4;
const MODULE_RESTART_DELAY: Duration = Duration::from_secs(5);

/// Configuration for starting a helper server.
#[derive(Clone, Debug)]
pub struct HelperConfig {
    /// Folder holding helper.json, cert.der and key.der.
    pub data_dir: PathBuf,
    /// Helper display name.
    pub name: String,
    /// Helper version text.
    pub version: String,
    /// Socket addresses to bind.
    pub listen: Vec<SocketAddr>,
    /// Maximum signed-in connections.
    pub max_signed_in: usize,
    /// Maximum not-yet-signed-in connections.
    pub max_pending: usize,
    /// Maximum not-yet-signed-in connections per peer address.
    pub max_pending_per_peer: usize,
}

impl HelperConfig {
    /// Creates a config with default connection limits.
    pub fn new(
        data_dir: impl Into<PathBuf>,
        name: impl Into<String>,
        listen: Vec<SocketAddr>,
    ) -> Self {
        Self {
            data_dir: data_dir.into(),
            name: name.into(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            listen,
            max_signed_in: DEFAULT_MAX_SIGNED_IN,
            max_pending: DEFAULT_MAX_PENDING,
            max_pending_per_peer: DEFAULT_MAX_PENDING_PER_PEER,
        }
    }
}

/// Error starting or using a helper.
#[derive(Debug, Error)]
pub enum HelperError {
    /// State files failed.
    #[error(transparent)]
    State(#[from] StateError),
    /// Module metadata is invalid.
    #[error(transparent)]
    Hub(#[from] HubError),
    /// A configured name or version is invalid.
    #[error("invalid helper name or version")]
    InvalidIdentity,
    /// The listen list is empty.
    #[error("no listen addresses given")]
    NoListenAddresses,
    /// Binding a listen address failed.
    #[error("could not bind {addr}: {source}")]
    Bind {
        /// Address text.
        addr: String,
        /// Underlying error.
        #[source]
        source: std::io::Error,
    },
    /// TLS setup failed.
    #[error("could not set up TLS: {0}")]
    Tls(#[from] rustls::Error),
    /// Internal lock failed.
    #[error("internal helper lock failed")]
    Lock,
}

/// Error opening a pairing code from a running helper.
#[derive(Debug, Error)]
pub enum OpenPairingError {
    /// All phone places are paired.
    #[error("all {MAX_PHONES} phone places are already paired")]
    TooManyPhones,
    /// State could not be read.
    #[error(transparent)]
    State(#[from] StateError),
    /// Pairing manager failed.
    #[error(transparent)]
    Pairing(#[from] PairingOpenError),
}

/// Status of one topic for `glance-helper status`.
#[derive(Clone, Debug)]
pub struct TopicStatus {
    /// Topic name.
    pub topic: Topic,
    /// Age of the last value, or None if never published.
    pub last_age: Option<Duration>,
}

/// Status of one module for `glance-helper status`.
#[derive(Clone, Debug)]
pub struct ModuleStatus {
    /// Module id.
    pub id: Ident,
    /// Topics and last value ages.
    pub topics: Vec<TopicStatus>,
}

/// Running helper status.
#[derive(Clone, Debug)]
pub struct HelperStatus {
    /// Helper id.
    pub id: Ident,
    /// Helper name.
    pub name: String,
    /// Helper version.
    pub version: String,
    /// Time since startup.
    pub uptime: Duration,
    /// Modules and their topic ages.
    pub modules: Vec<ModuleStatus>,
    /// Distinct signed-in phones currently connected.
    pub connected_phones: usize,
}

#[derive(Clone)]
struct ConnEntry {
    state: ConnState,
    close_tx: watch::Sender<bool>,
    done_rx: watch::Receiver<bool>,
}

#[derive(Clone)]
enum ConnState {
    Pending { peer: IpAddr },
    SignedIn { phone_id: Ident },
}

struct RegistryState {
    next_id: u64,
    entries: BTreeMap<u64, ConnEntry>,
}

struct Registry {
    inner: Mutex<RegistryState>,
}

struct Admitted {
    id: u64,
    close_rx: watch::Receiver<bool>,
    done_tx: watch::Sender<bool>,
}

impl Registry {
    fn new() -> Self {
        Self {
            inner: Mutex::new(RegistryState {
                next_id: 1,
                entries: BTreeMap::new(),
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, RegistryState> {
        match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    fn admit_pending(
        &self,
        peer: IpAddr,
        max_pending: usize,
        max_per_peer: usize,
    ) -> Option<Admitted> {
        if max_pending == 0 || max_per_peer == 0 {
            return None;
        }
        let mut state = self.lock();
        let pending_ids: Vec<u64> = state
            .entries
            .iter()
            .filter(|(_, entry)| matches!(entry.state, ConnState::Pending { .. }))
            .map(|(id, _)| *id)
            .collect();
        if pending_ids.len() >= max_pending
            && let Some(oldest) = pending_ids.first().copied()
            && let Some(entry) = state.entries.remove(&oldest)
        {
            entry.close_tx.send_replace(true);
        }
        let peer_ids: Vec<u64> = state
            .entries
            .iter()
            .filter(|(_, entry)| matches!(entry.state, ConnState::Pending { peer: p } if p == peer))
            .map(|(id, _)| *id)
            .collect();
        if peer_ids.len() >= max_per_peer
            && let Some(oldest) = peer_ids.first().copied()
            && let Some(entry) = state.entries.remove(&oldest)
        {
            entry.close_tx.send_replace(true);
        }
        let id = state.next_id;
        state.next_id = state.next_id.wrapping_add(1);
        let (close_tx, close_rx) = watch::channel(false);
        let (done_tx, done_rx) = watch::channel(false);
        state.entries.insert(
            id,
            ConnEntry {
                state: ConnState::Pending { peer },
                close_tx,
                done_rx,
            },
        );
        Some(Admitted {
            id,
            close_rx,
            done_tx,
        })
    }

    fn promote(&self, id: u64, phone_id: &Ident, max_signed_in: usize) -> bool {
        let mut state = self.lock();
        let Some(entry) = state.entries.get(&id) else {
            return false;
        };
        if !matches!(entry.state, ConnState::Pending { .. }) {
            return false;
        }
        let same_phone: Vec<u64> = state
            .entries
            .iter()
            .filter(|(entry_id, entry)| {
                **entry_id != id
                    && matches!(
                        &entry.state,
                        ConnState::SignedIn { phone_id: existing, .. } if existing == phone_id
                    )
            })
            .map(|(entry_id, _)| *entry_id)
            .collect();
        if same_phone.len() >= 2 {
            let to_close = same_phone.len() - 1;
            for old in same_phone.into_iter().take(to_close) {
                if let Some(entry) = state.entries.remove(&old) {
                    entry.close_tx.send_replace(true);
                }
            }
        }
        // Re-check signed-in count after closing this phone's old connections.
        let signed_in_count = state
            .entries
            .values()
            .filter(|entry| matches!(entry.state, ConnState::SignedIn { .. }))
            .count();
        if signed_in_count >= max_signed_in {
            return false;
        }
        if let Some(entry) = state.entries.get_mut(&id) {
            entry.state = match entry.state {
                ConnState::Pending { .. } => ConnState::SignedIn {
                    phone_id: phone_id.clone(),
                },
                _ => return false,
            };
        }
        true
    }

    fn remove(&self, id: u64) {
        let mut state = self.lock();
        state.entries.remove(&id);
    }

    fn remove_phone_connections(&self, phone_id: &Ident) -> Vec<watch::Receiver<bool>> {
        let mut state = self.lock();
        let ids: Vec<u64> = state
            .entries
            .iter()
            .filter(|(_, entry)| {
                matches!(
                    &entry.state,
                    ConnState::SignedIn { phone_id: existing, .. } if existing == phone_id
                )
            })
            .map(|(id, _)| *id)
            .collect();
        let mut done = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(entry) = state.entries.remove(&id) {
                entry.close_tx.send_replace(true);
                done.push(entry.done_rx);
            }
        }
        done
    }

    fn close_all(&self) -> Vec<watch::Receiver<bool>> {
        let mut state = self.lock();
        let entries: Vec<ConnEntry> = std::mem::take(&mut state.entries).into_values().collect();
        let mut done = Vec::with_capacity(entries.len());
        for entry in entries {
            entry.close_tx.send_replace(true);
            done.push(entry.done_rx);
        }
        done
    }

    fn connected_phones(&self) -> usize {
        let state = self.lock();
        let phones: HashSet<Ident> = state
            .entries
            .values()
            .filter_map(|entry| match &entry.state {
                ConnState::SignedIn { phone_id, .. } => Some(phone_id.clone()),
                ConnState::Pending { .. } => None,
            })
            .collect();
        phones.len()
    }
}

struct Inner {
    config: HelperConfig,
    store: Arc<Store>,
    hub: Hub,
    pairing: PairingManager,
    registry: Arc<Registry>,
    auth: Mutex<()>,
    tls_acceptor: TlsAcceptor,
    clock_origin: Instant,
    shutdown_tx: watch::Sender<bool>,
}

impl Inner {
    fn clock_ms(&self) -> u64 {
        u64::try_from(self.clock_origin.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

/// Entry point used to create one helper server.
pub struct Helper;

impl Helper {
    /// Binds listeners, opens state and starts serving until shutdown.
    pub async fn start(
        config: HelperConfig,
        modules: Vec<Box<dyn Module>>,
    ) -> Result<HelperHandle, HelperError> {
        if !is_valid_helper_name(&config.name) || !is_valid_version(&config.version) {
            return Err(HelperError::InvalidIdentity);
        }
        if config.listen.is_empty() {
            return Err(HelperError::NoListenAddresses);
        }

        let (store, identity) = Store::open(&config.data_dir)?;
        let store = Arc::new(store);
        let tls_config = build_tls_config(&identity)?;
        let tls_acceptor = TlsAcceptor::from(Arc::new(tls_config));

        let (hub, runtimes) = Hub::new(modules)?;

        let mut listeners = Vec::new();
        let mut local_addrs = Vec::new();
        for addr in &config.listen {
            let listener = TcpListener::bind(addr)
                .await
                .map_err(|source| HelperError::Bind {
                    addr: addr.to_string(),
                    source,
                })?;
            let local = listener.local_addr().map_err(|source| HelperError::Bind {
                addr: addr.to_string(),
                source,
            })?;
            local_addrs.push(local);
            listeners.push(listener);
        }

        let helper_id = identity.id.clone();
        let name = config.name.clone();
        let fingerprint = identity.fingerprint;
        let pairing = PairingManager::new(helper_id.clone(), name.clone(), fingerprint);
        let registry = Arc::new(Registry::new());
        let (shutdown_tx, _) = watch::channel(false);
        let inner = Arc::new(Inner {
            config: config.clone(),
            store: Arc::clone(&store),
            hub: hub.clone(),
            pairing,
            registry: Arc::clone(&registry),
            auth: Mutex::new(()),
            tls_acceptor,
            clock_origin: Instant::now(),
            shutdown_tx,
        });

        let server_inner = Arc::clone(&inner);
        let server = tokio::spawn(async move {
            run_server(server_inner, listeners, hub, runtimes).await;
        });

        let port = local_addrs.first().map(|addr| addr.port()).unwrap_or(0);
        let announcement =
            match crate::discovery::Announcement::start(helper_id.as_str(), &config.name, port) {
                Ok(announcement) => Some(announcement),
                Err(error) => {
                    tracing::warn!(error = %error, "mDNS helper announcement unavailable");
                    None
                }
            };

        Ok(HelperHandle {
            inner,
            server: Mutex::new(Some(server)),
            announcement: Mutex::new(announcement),
            local_addrs,
        })
    }
}

/// Handle used to inspect and control a running helper.
pub struct HelperHandle {
    inner: Arc<Inner>,
    server: Mutex<Option<tokio::task::JoinHandle<()>>>,
    announcement: Mutex<Option<crate::discovery::Announcement>>,
    local_addrs: Vec<SocketAddr>,
}

impl HelperHandle {
    /// Returns the actual bound listen addresses.
    pub fn local_addrs(&self) -> &[SocketAddr] {
        &self.local_addrs
    }

    /// Returns the SHA-256 fingerprint of the helper certificate.
    pub fn fingerprint(&self) -> [u8; 32] {
        // The pairing manager holds the same fingerprint; keep it in one place there.
        self.inner.pairing_fingerprint()
    }

    /// Opens a one-time pairing code for the given permissions and addresses.
    pub fn open_pairing(
        &self,
        permissions: Permissions,
        addresses: Vec<String>,
    ) -> Result<PairingHandle, OpenPairingError> {
        let phones = self.inner.store.phones().map_err(OpenPairingError::State)?;
        if phones.len() >= MAX_PHONES {
            return Err(OpenPairingError::TooManyPhones);
        }
        let handle = self
            .inner
            .pairing
            .open(permissions, addresses, Instant::now())
            .map_err(OpenPairingError::Pairing)?;
        Ok(handle)
    }

    /// Returns all paired phones from disk.
    pub fn devices(&self) -> Result<Vec<StoredPhone>, StateError> {
        self.inner.store.phones()
    }

    /// Removes a phone from disk first, then closes its connections.
    pub async fn revoke(&self, id: &Ident) -> Result<bool, HelperError> {
        let guard = match self.inner.auth.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let removed = self.inner.store.revoke(id)?;
        if removed.is_none() {
            return Ok(false);
        }
        let done = self.inner.registry.remove_phone_connections(id);
        drop(guard);
        for rx in done {
            wait_watch_true(rx).await;
        }
        tracing::info!(phone = %id, "phone revoked");
        Ok(true)
    }

    /// Returns a status snapshot for the status command.
    pub fn status(&self) -> HelperStatus {
        let modules = self
            .inner
            .hub
            .module_snapshots()
            .into_iter()
            .map(|snapshot| ModuleStatus {
                id: snapshot.id,
                topics: snapshot
                    .topics
                    .into_iter()
                    .map(|topic| TopicStatus {
                        topic: topic.topic,
                        last_age: topic.last_age,
                    })
                    .collect(),
            })
            .collect();
        HelperStatus {
            id: self.inner.pairing_helper_id(),
            name: self.inner.config.name.clone(),
            version: self.inner.config.version.clone(),
            uptime: self.inner.clock_origin.elapsed(),
            modules,
            connected_phones: self.inner.registry.connected_phones(),
        }
    }

    /// Stops listening, closes connections and waits for tasks to finish.
    pub async fn shutdown(&self) {
        self.inner.shutdown_tx.send_replace(true);
        let handle = match self.server.lock() {
            Ok(mut guard) => guard.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        if let Some(handle) = handle {
            let _ = handle.await;
        }
        let announcement = match self.announcement.lock() {
            Ok(mut guard) => guard.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        if let Some(announcement) = announcement {
            announcement.shutdown();
        }
    }
}

impl Inner {
    fn pairing_fingerprint(&self) -> [u8; 32] {
        // The fingerprint is public; keep it on the pairing manager via a small method.
        self.pairing.fingerprint()
    }

    fn pairing_helper_id(&self) -> Ident {
        self.pairing.helper_id()
    }
}

async fn run_server(
    inner: Arc<Inner>,
    listeners: Vec<TcpListener>,
    hub: Hub,
    runtimes: Vec<(Arc<dyn Module>, ModuleContext)>,
) {
    let mut shutdown = inner.shutdown_tx.subscribe();
    let mut module_tasks = tokio::task::JoinSet::new();
    for (module, ctx) in runtimes {
        let shutdown_rx = inner.shutdown_tx.subscribe();
        module_tasks.spawn(supervise_module(module, ctx, shutdown_rx));
    }

    let (accepted_tx, mut accepted_rx) = mpsc::channel::<(TcpStream, SocketAddr)>(64);
    let mut accept_tasks = Vec::new();
    for listener in listeners {
        let tx = accepted_tx.clone();
        let shutdown_rx = inner.shutdown_tx.subscribe();
        accept_tasks.push(tokio::spawn(accept_loop(listener, tx, shutdown_rx)));
    }
    drop(accepted_tx);

    let mut connections: tokio::task::JoinSet<()> = tokio::task::JoinSet::new();
    loop {
        if *shutdown.borrow() {
            break;
        }
        tokio::select! {
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
            accepted = accepted_rx.recv() => {
                if let Some((stream, peer)) = accepted {
                    tracing::info!(peer = %peer.ip(), "connection accepted");
                    if let Some(admitted) = inner.registry.admit_pending(
                        peer.ip(),
                        inner.config.max_pending,
                        inner.config.max_pending_per_peer,
                    ) {
                        let registry = Arc::clone(&inner.registry);
                        let task_inner = Arc::clone(&inner);
                        let close_rx = admitted.close_rx;
                        let id = admitted.id;
                        let done_tx = admitted.done_tx;
                        connections.spawn(async move {
                            let mut guard = ConnectionGuard {
                                registry,
                                id,
                                done_tx: Some(done_tx),
                            };
                            let closed = wait_watch_true(close_rx.clone());
                            tokio::pin!(closed);
                            tokio::select! {
                                _ = &mut closed => {}
                                _ = run_connection(stream, peer, task_inner, id) => {}
                            }
                            if let Some(tx) = guard.done_tx.take() {
                                let _ = tx.send_replace(true);
                            }
                        });
                    } else {
                        drop(stream);
                    }
                }
            }
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
        }
    }

    // Close connections and wait for them, listeners and supervisors.
    let done = inner.registry.close_all();
    drop(accepted_rx);
    for rx in done {
        wait_watch_true(rx).await;
    }
    while connections.join_next().await.is_some() {}
    for task in accept_tasks {
        let _ = task.await;
    }
    while module_tasks.join_next().await.is_some() {}
    let _ = hub;
}

struct ConnectionGuard {
    registry: Arc<Registry>,
    id: u64,
    done_tx: Option<watch::Sender<bool>>,
}

struct SubscriberGuard {
    hub: Hub,
    id: u64,
}

impl Drop for SubscriberGuard {
    fn drop(&mut self) {
        self.hub.remove_subscriber(self.id);
    }
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.registry.remove(self.id);
        if let Some(tx) = self.done_tx.take() {
            tx.send_replace(true);
        }
    }
}

async fn accept_loop(
    listener: TcpListener,
    tx: mpsc::Sender<(TcpStream, SocketAddr)>,
    mut shutdown: watch::Receiver<bool>,
) {
    loop {
        if *shutdown.borrow() {
            return;
        }
        tokio::select! {
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    return;
                }
            }
            result = listener.accept() => {
                match result {
                    Ok((stream, peer)) => {
                        if tx.send((stream, peer)).await.is_err() {
                            return;
                        }
                    }
                    Err(error) => {
                        tracing::warn!(error = %error, "socket accept failed; retrying after a short pause");
                        tokio::select! {
                            _ = tokio::time::sleep(Duration::from_millis(100)) => {}
                            _ = shutdown.changed() => return,
                        }
                    }
                }
            }
        }
    }
}

async fn supervise_module(
    module: Arc<dyn Module>,
    ctx: ModuleContext,
    mut shutdown: watch::Receiver<bool>,
) {
    let id = module.info().id;
    loop {
        if *shutdown.borrow() {
            return;
        }
        let module_clone = Arc::clone(&module);
        let ctx_clone = ctx.clone();
        let task_id = id.clone();
        let mut handle = tokio::spawn(async move {
            let result = std::panic::AssertUnwindSafe(module_clone.run(ctx_clone))
                .catch_unwind()
                .await;
            match result {
                Ok(()) => tracing::warn!(module = %task_id, "module returned; restarting"),
                Err(_) => tracing::error!(module = %task_id, "module panicked; restarting"),
            }
        });
        tokio::select! {
            _ = &mut handle => {
                let _ = handle.await;
            }
            _ = shutdown.changed() => {
                handle.abort();
                return;
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(MODULE_RESTART_DELAY) => {}
            _ = shutdown.changed() => return,
        }
    }
}

type WsServerStream = WebSocketStream<TlsStream<TcpStream>>;

async fn run_connection(stream: TcpStream, peer: SocketAddr, inner: Arc<Inner>, conn_id: u64) {
    let initial = async {
        let tls = inner.tls_acceptor.accept(stream).await.map_err(|error| {
            tracing::debug!(peer = %peer.ip(), error = %error, "TLS accept failed");
        })?;
        let ws_config = WebSocketConfig::default()
            .max_message_size(Some(MAX_CLIENT_BYTES))
            .max_frame_size(Some(MAX_CLIENT_BYTES));
        let mut ws = accept_async_with_config(tls, Some(ws_config))
            .await
            .map_err(|error| {
                tracing::debug!(peer = %peer.ip(), error = %error, "WebSocket upgrade failed");
            })?;
        let first = read_first_message(&mut ws).await?;
        Ok::<(WsServerStream, ClientMessage), ()>((ws, first))
    };

    let Ok(Ok((mut ws, first))) = tokio::time::timeout(HANDSHAKE_LIMIT, initial).await else {
        return;
    };

    let _ = handle_first_message(&mut ws, peer, first, &inner, conn_id).await;
    // Closing after pair or refused finishes the connection.
    let _ = tokio::time::timeout(SEND_LIMIT, ws.close(None)).await;
}

async fn read_first_message(ws: &mut WsServerStream) -> Result<ClientMessage, ()> {
    match ws.next().await {
        Some(Ok(Message::Text(text))) => decode_client(text.as_str()).map_err(|_| ()),
        Some(Ok(_)) => Err(()),
        _ => Err(()),
    }
}

async fn handle_first_message(
    ws: &mut WsServerStream,
    peer: SocketAddr,
    first: ClientMessage,
    inner: &Arc<Inner>,
    conn_id: u64,
) -> Result<(), ()> {
    match first {
        ClientMessage::Pair {
            min_protocol,
            max_protocol,
            device_name,
            proof,
        } => {
            handle_pair(
                ws,
                peer,
                min_protocol,
                max_protocol,
                device_name,
                proof,
                inner,
            )
            .await
        }
        ClientMessage::Hello {
            min_protocol,
            max_protocol,
            credential,
            topics,
        } => {
            handle_hello(
                ws,
                peer,
                HelloRequest {
                    min_protocol,
                    max_protocol,
                    credential,
                    topics,
                },
                inner,
                conn_id,
            )
            .await
        }
        _ => Err(()),
    }
}

async fn handle_pair(
    ws: &mut WsServerStream,
    peer: SocketAddr,
    min_protocol: u16,
    max_protocol: u16,
    device_name: String,
    proof: glance_protocol::Proof,
    inner: &Arc<Inner>,
) -> Result<(), ()> {
    if negotiate(min_protocol, max_protocol).is_err() {
        tracing::warn!(peer = %peer.ip(), reason = "version", "pairing refused");
        send_refused(ws, RefusedReason::Version).await?;
        return Ok(());
    }

    let claim = match inner.pairing.try_pair(peer.ip(), Instant::now(), &proof) {
        Ok(claim) => claim,
        Err(PairFailure::PairingClosed) => {
            tracing::warn!(peer = %peer.ip(), reason = "pairing_closed", "pairing refused");
            send_refused(ws, RefusedReason::PairingClosed).await?;
            return Ok(());
        }
        Err(PairFailure::BadCode) => {
            tracing::warn!(peer = %peer.ip(), reason = "bad_pairing_code", "pairing refused");
            send_refused(ws, RefusedReason::BadPairingCode).await?;
            return Ok(());
        }
    };

    let mut random = [0u8; 32];
    if getrandom::fill(&mut random).is_err() {
        claim.abort();
        tracing::error!(peer = %peer.ip(), "random source failed during pairing");
        send_refused(ws, RefusedReason::Busy).await?;
        return Ok(());
    }
    let credential = Secret::from_bytes(random);
    let hash = credential.hash();
    let phone_name = device_name.trim().to_string();
    let permissions = claim.permissions;
    let helper_proof = claim.helper_proof.clone();

    let stored = match inner
        .store
        .add_phone(&phone_name, hash, permissions, unix_now())
    {
        Ok(phone) => phone,
        Err(error) => {
            claim.abort();
            tracing::error!(peer = %peer.ip(), error = %error, "could not save paired phone");
            send_refused(ws, RefusedReason::Busy).await?;
            return Ok(());
        }
    };

    tracing::info!(peer = %peer.ip(), phone = %stored.id, "phone paired");
    claim.complete(phone_name);
    let message = ServerMessage::Paired {
        credential,
        proof: helper_proof,
        helper: helper_info(inner),
        permissions,
    };
    send_server(ws, &message).await?;
    Ok(())
}

struct HelloRequest {
    min_protocol: u16,
    max_protocol: u16,
    credential: Secret,
    topics: Vec<Topic>,
}

async fn handle_hello(
    ws: &mut WsServerStream,
    peer: SocketAddr,
    request: HelloRequest,
    inner: &Arc<Inner>,
    conn_id: u64,
) -> Result<(), ()> {
    let HelloRequest {
        min_protocol,
        max_protocol,
        credential,
        topics,
    } = request;
    let protocol = match negotiate(min_protocol, max_protocol) {
        Ok(protocol) => protocol,
        Err(_) => {
            tracing::warn!(peer = %peer.ip(), reason = "version", "sign-in refused");
            send_refused(ws, RefusedReason::Version).await?;
            return Ok(());
        }
    };

    let hash = credential.hash();
    let phone = {
        let auth_guard = match inner.auth.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let phone = match inner.store.find_by_hash(&hash) {
            Ok(Some(phone)) => phone,
            Ok(None) => {
                tracing::warn!(peer = %peer.ip(), reason = "bad_credential", "sign-in refused");
                drop(auth_guard);
                send_refused(ws, RefusedReason::BadCredential).await?;
                return Ok(());
            }
            Err(error) => {
                tracing::error!(peer = %peer.ip(), error = %error, "could not read state during sign-in");
                drop(auth_guard);
                send_refused(ws, RefusedReason::Busy).await?;
                return Ok(());
            }
        };
        if !inner
            .registry
            .promote(conn_id, &phone.id, inner.config.max_signed_in)
        {
            tracing::warn!(peer = %peer.ip(), phone = %phone.id, reason = "busy", "sign-in refused");
            drop(auth_guard);
            send_refused(ws, RefusedReason::Busy).await?;
            return Ok(());
        }
        let _ = inner.store.touch_last_seen(&phone.id, unix_now());
        phone
    };

    tracing::info!(peer = %peer.ip(), phone = %phone.id, "phone signed in");
    let welcome = ServerMessage::Welcome {
        protocol,
        clock_ms: inner.clock_ms(),
        helper: helper_info(inner),
        modules: inner.hub.modules_info(),
        permissions: phone.permissions,
    };
    send_server(ws, &welcome).await?;

    run_signed_in(ws, &phone, topics, inner).await
}

async fn run_signed_in(
    ws: &mut WsServerStream,
    phone: &StoredPhone,
    initial_topics: Vec<Topic>,
    inner: &Arc<Inner>,
) -> Result<(), ()> {
    let view = phone.permissions.view;
    let mut updates_rx = inner.hub.subscribe_updates();
    let mut hub_id = None;
    let mut subscriptions: Vec<Topic> = Vec::new();
    let mut sent_versions = std::collections::HashMap::new();

    let mut subscription_guard: Option<SubscriberGuard> = None;
    if view {
        let (id, clean) = inner.hub.register_subscriber(&initial_topics);
        hub_id = Some(id);
        subscription_guard = Some(SubscriberGuard {
            hub: inner.hub.clone(),
            id,
        });
        subscriptions = clean;
        let updates =
            inner
                .hub
                .pending_updates(&subscriptions, &mut sent_versions, true, Instant::now());
        send_updates(ws, updates).await?;
    }

    let (command_tx, mut command_rx) = mpsc::channel::<(u64, Result<(), String>)>(8);
    let mut command_tasks = tokio::task::JoinSet::new();
    let active_commands = Arc::new(AtomicUsize::new(0));

    let _subscription_guard = subscription_guard;
    let mut last_received = Instant::now();
    let mut ping_at = Instant::now() + PING_INTERVAL;

    loop {
        tokio::select! {
            frame = ws.next() => {
                match frame {
                    Some(Ok(Message::Text(text))) => {
                        last_received = Instant::now();
                        let Ok(message) = decode_client(text.as_str()) else {
                            return Err(());
                        };
                        match message {
                            ClientMessage::Subscribe { topics } => {
                                if let Some(id) = hub_id {
                                    subscriptions = inner.hub.set_subscriptions(id, &topics);
                                    let updates = inner.hub.pending_updates(
                                        &subscriptions,
                                        &mut sent_versions,
                                        true,
                                        Instant::now(),
                                    );
                                    send_updates(ws, updates).await?;
                                }
                            }
                            ClientMessage::Command { id, module, action, deadline_ms } => {
                                handle_command(
                                    ws,
                                    &inner.hub,
                                    &phone.permissions,
                                    id,
                                    module,
                                    action,
                                    deadline_ms,
                                    inner.clock_ms(),
                                    &active_commands,
                                    &command_tx,
                                    &mut command_tasks,
                                ).await?;
                            }
                            _ => return Err(()),
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        last_received = Instant::now();
                        let _ = tokio::time::timeout(SEND_LIMIT, ws.send(Message::Pong(payload))).await;
                    }
                    Some(Ok(Message::Pong(_))) | Some(Ok(Message::Frame(_))) => {
                        last_received = Instant::now();
                    }
                    Some(Ok(Message::Binary(_))) | Some(Ok(Message::Close(_))) | None | Some(Err(_)) => {
                        return Err(());
                    }
                }
            }
            _ = tokio::time::sleep_until(ping_at) => {
                ping_at = Instant::now() + PING_INTERVAL;
                if last_received.elapsed() >= IDLE_LIMIT {
                    return Ok(());
                }
                let payload = encode_clock(inner.clock_ms());
                send_frame_with_limit(ws, Message::Ping(payload.to_vec().into())).await?;
            }
            _ = tokio::time::sleep_until(last_received + IDLE_LIMIT) => {
                return Ok(());
            }
            changed = updates_rx.changed() => {
                if changed.is_err() {
                    return Ok(());
                }
                if let Some(id) = hub_id {
                    let _ = id;
                    let updates = inner.hub.pending_updates(
                        &subscriptions,
                        &mut sent_versions,
                        false,
                        Instant::now(),
                    );
                    send_updates(ws, updates).await?;
                }
            }
            result = command_rx.recv() => {
                if let Some((id, outcome)) = result {
                    let error = outcome.err().map(clamp_error);
                    send_server(ws, &ServerMessage::Result { id, error }).await?;
                }
            }
            Some(_) = command_tasks.join_next(), if !command_tasks.is_empty() => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_command(
    ws: &mut WsServerStream,
    hub: &Hub,
    permissions: &Permissions,
    id: u64,
    module_id: Ident,
    action_id: Ident,
    deadline_ms: u64,
    now_ms: u64,
    active: &Arc<AtomicUsize>,
    result_tx: &mpsc::Sender<(u64, Result<(), String>)>,
    command_tasks: &mut tokio::task::JoinSet<()>,
) -> Result<(), ()> {
    let error = if !hub.has_module(&module_id) {
        Some("unknown module".to_string())
    } else if !hub.has_action(&module_id, &action_id) {
        Some("unknown action".to_string())
    } else {
        match hub.resolve_action(&module_id, &action_id) {
            Some(target) if !target.permission.allowed(permissions) => {
                Some("permission denied".to_string())
            }
            Some(_) if deadline_ms <= now_ms => Some("command expired".to_string()),
            Some(_)
                if deadline_ms > now_ms.saturating_add(COMMAND_LIFETIME_MS + DEADLINE_SLACK_MS) =>
            {
                Some("deadline too far ahead".to_string())
            }
            Some(_) if active.load(Ordering::SeqCst) >= MAX_RUNNING_COMMANDS => {
                Some("too many running commands".to_string())
            }
            Some(target) => {
                active.fetch_add(1, Ordering::SeqCst);
                let active_clone = Arc::clone(active);
                let tx = result_tx.clone();
                command_tasks.spawn(async move {
                    let module = target.module;
                    let action = action_id;
                    let future =
                        std::panic::AssertUnwindSafe(module.handle_action(&action)).catch_unwind();
                    let outcome = match tokio::time::timeout(COMMAND_TIMEOUT, future).await {
                        Ok(Ok(result)) => result,
                        Ok(Err(_panic)) => Err("action failed".to_string()),
                        Err(_) => Err("command timed out".to_string()),
                    };
                    active_clone.fetch_sub(1, Ordering::SeqCst);
                    let _ = tx.send((id, outcome)).await;
                });
                None
            }
            None => Some("unknown action".to_string()),
        }
    };
    if let Some(error) = error {
        send_server(
            ws,
            &ServerMessage::Result {
                id,
                error: Some(error),
            },
        )
        .await?;
    }
    Ok(())
}

fn clamp_error(error: String) -> String {
    if error.chars().count() <= 256 {
        error
    } else {
        error.chars().take(256).collect()
    }
}

async fn send_updates(
    ws: &mut WsServerStream,
    updates: Vec<crate::module::PendingUpdate>,
) -> Result<(), ()> {
    for update in updates {
        let message = ServerMessage::Update {
            topic: update.topic,
            value: update.value,
            age_ms: update.age_ms,
            ttl_ms: update.ttl_ms,
        };
        send_server(ws, &message).await?;
    }
    Ok(())
}

async fn send_refused(ws: &mut WsServerStream, reason: RefusedReason) -> Result<(), ()> {
    send_server(ws, &ServerMessage::Refused { reason }).await
}

async fn send_server(ws: &mut WsServerStream, message: &ServerMessage) -> Result<(), ()> {
    let text = encode_server(message).map_err(|_| ())?;
    send_frame_with_limit(ws, Message::Text(text.into())).await
}

async fn send_frame_with_limit(ws: &mut WsServerStream, message: Message) -> Result<(), ()> {
    match tokio::time::timeout(SEND_LIMIT, ws.send(message)).await {
        Ok(Ok(())) => Ok(()),
        _ => Err(()),
    }
}

fn helper_info(inner: &Inner) -> glance_protocol::HelperInfo {
    glance_protocol::HelperInfo {
        id: inner.pairing_helper_id(),
        name: inner.config.name.clone(),
        version: inner.config.version.clone(),
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

async fn wait_watch_true(mut rx: watch::Receiver<bool>) {
    loop {
        if *rx.borrow() {
            return;
        }
        if rx.changed().await.is_err() {
            return;
        }
    }
}

fn ring_provider() -> Arc<rustls::crypto::CryptoProvider> {
    #[allow(deprecated)]
    Arc::new(rustls::crypto::ring::default_provider())
}

fn build_tls_config(identity: &HelperIdentity) -> Result<rustls::ServerConfig, HelperError> {
    let provider = ring_provider();
    let cert = rustls::pki_types::CertificateDer::from(identity.cert_der.clone());
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(
        identity.key_der.clone(),
    ));
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(HelperError::Tls)?
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .map_err(HelperError::Tls)?;
    Ok(config)
}

fn is_valid_helper_name(name: &str) -> bool {
    if name.chars().any(char::is_control) {
        return false;
    }
    let count = name.trim().chars().count();
    (1..=64).contains(&count)
}

fn is_valid_version(version: &str) -> bool {
    (1..=32).contains(&version.chars().count())
}
