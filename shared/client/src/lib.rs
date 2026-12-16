//! Small Glance client library for pairing and one helper WebSocket connection.

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use glance_protocol::{
    ClientMessage, ClockEstimate, HelperInfo, Ident, MIN_PROTOCOL_VERSION, Module,
    PairingCode, PairingOffer, Permissions, RefusedReason, Secret, ServerMessage, Topic,
    COMMAND_LIFETIME_MS, MAX_SERVER_BYTES, PROTOCOL_VERSION, decode_clock, decode_server,
    encode_client,
};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, Error as TlsError, SignatureScheme};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::{WebSocketStream, client_async_with_config};

const PER_ADDRESS_LIMIT: Duration = Duration::from_secs(3);
const PAIRING_TOTAL_LIMIT: Duration = Duration::from_secs(20);
const SEND_LIMIT: Duration = Duration::from_secs(10);
const SERVER_NAME: &str = "helper.example";

/// Error from pairing or connecting to a helper.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ClientError {
    /// No address could be reached.
    #[error("helper is unreachable")]
    Unreachable,
    /// The helper certificate did not match the pinned fingerprint or failed handshake proof.
    #[error("helper certificate does not match")]
    WrongCertificate,
    /// The helper refused with a protocol reason.
    #[error("helper refused: {0:?}")]
    Refused(RefusedReason),
    /// The helper did not prove that it knows the pairing code.
    #[error("helper could not prove the pairing code")]
    BadHelperProof,
    /// The typed pairing code is invalid.
    #[error("invalid pairing code")]
    InvalidCode,
    /// The message or handshake did not follow the protocol.
    #[error("protocol error")]
    Protocol,
}

/// Result of a successful pairing.
#[derive(Clone, Debug)]
pub struct PairedHelper {
    /// Helper identity and version.
    pub helper: HelperInfo,
    /// SHA-256 of the certificate that was accepted.
    pub fingerprint: [u8; 32],
    /// Addresses to try when connecting.
    pub addresses: Vec<String>,
    /// New per-phone credential.
    pub credential: Secret,
    /// Permissions granted to this phone.
    pub permissions: Permissions,
}

/// Welcome information returned by a signed-in connection.
#[derive(Clone, Debug)]
pub struct Welcome {
    /// Agreed protocol version.
    pub protocol: u16,
    /// Helper clock when the welcome was sent.
    pub clock_ms: u64,
    /// Helper identity.
    pub helper: HelperInfo,
    /// Modules offered by the helper.
    pub modules: Vec<Module>,
    /// Permissions for this phone.
    pub permissions: Permissions,
}

/// One live signed-in WebSocket connection.
pub struct Connection {
    ws: WebSocketStream<TlsStream<TcpStream>>,
    /// Welcome data received when signing in.
    pub welcome: Welcome,
    clock: ClockEstimate,
    local_origin: tokio::time::Instant,
    next_command_id: u64,
}

struct FingerprintVerifier {
    expected: Option<[u8; 32]>,
    seen: Mutex<Option<[u8; 32]>>,
    rejected: Arc<AtomicBool>,
    algorithms: rustls::crypto::WebPkiSupportedAlgorithms,
}

impl fmt::Debug for FingerprintVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FingerprintVerifier")
            .field("expected", &self.expected)
            .finish_non_exhaustive()
    }
}

impl ServerCertVerifier for FingerprintVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        // Names, dates and authorities are ignored on purpose: helpers use a self-signed
        // certificate whose SHA-256 fingerprint comes from pairing or a typed code.
        let digest = Sha256::digest(end_entity.as_ref());
        let mut fingerprint = [0u8; 32];
        fingerprint.copy_from_slice(&digest);
        {
            let mut seen = match self.seen.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            *seen = Some(fingerprint);
        }
        if let Some(expected) = self.expected {
            if fingerprint != expected {
                self.rejected.store(true, Ordering::SeqCst);
                return Err(TlsError::General("certificate fingerprint mismatch".to_string()));
            }
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        self.rejected.store(true, Ordering::SeqCst);
        Err(TlsError::General("TLS 1.2 is not supported".to_string()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        // The handshake signature must still be checked with rustls' own verifier; otherwise
        // anybody who copied the public certificate could pose as the helper.
        match rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algorithms) {
            Ok(valid) => Ok(valid),
            Err(error) => {
                self.rejected.store(true, Ordering::SeqCst);
                Err(error)
            }
        }
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

impl FingerprintVerifier {
    fn seen_fingerprint(&self) -> Option<[u8; 32]> {
        match self.seen.lock() {
            Ok(guard) => *guard,
            Err(poisoned) => *poisoned.into_inner(),
        }
    }
}

fn ring_provider() -> Arc<rustls::crypto::CryptoProvider> {
    #[allow(deprecated)]
    Arc::new(rustls::crypto::ring::default_provider())
}

fn build_client_config(
    expected: Option<[u8; 32]>,
) -> Result<
    (
        Arc<rustls::ClientConfig>,
        Arc<FingerprintVerifier>,
        Arc<AtomicBool>,
    ),
    ClientError,
> {
    let provider = ring_provider();
    let rejected = Arc::new(AtomicBool::new(false));
    let verifier = Arc::new(FingerprintVerifier {
        expected,
        seen: Mutex::new(None),
        rejected: Arc::clone(&rejected),
        algorithms: provider.signature_verification_algorithms,
    });
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|_| ClientError::Protocol)?
        .dangerous()
        .with_custom_certificate_verifier(verifier.clone())
        .with_no_client_auth();
    Ok((Arc::new(config), verifier, rejected))
}

fn map_tls_error(rejected: &AtomicBool) -> ClientError {
    if rejected.load(Ordering::SeqCst) {
        ClientError::WrongCertificate
    } else {
        ClientError::Unreachable
    }
}

/// Pairs from a scanned QR pair offer, trying its addresses in order.
pub async fn pair(offer: &PairingOffer, device_name: &str) -> Result<PairedHelper, ClientError> {
    let future = async {
        let mut last_error = ClientError::Unreachable;
        for address in &offer.addresses {
            match timeout(
                PER_ADDRESS_LIMIT,
                pair_attempt(
                    address,
                    Some(offer.fingerprint),
                    &offer.code,
                    device_name,
                    Some(&offer.helper_id),
                    offer.addresses.clone(),
                ),
            )
            .await
            {
                Ok(Ok(paired)) => return Ok(paired),
                Ok(Err(ClientError::Unreachable)) => {
                    last_error = ClientError::Unreachable;
                }
                Ok(Err(error)) => return Err(error),
                Err(_) => {
                    last_error = ClientError::Unreachable;
                }
            }
        }
        Err(last_error)
    };
    match timeout(PAIRING_TOTAL_LIMIT, future).await {
        Ok(result) => result,
        Err(_) => Err(ClientError::Unreachable),
    }
}

/// Pairs with a typed address and pairing code.
pub async fn pair_typed(
    address: &str,
    code: &str,
    device_name: &str,
) -> Result<PairedHelper, ClientError> {
    let code = PairingCode::parse(code).map_err(|_| ClientError::InvalidCode)?;
    let future = async {
        match timeout(
            PER_ADDRESS_LIMIT,
            pair_attempt(
                address,
                None,
                &code,
                device_name,
                None,
                vec![address.to_string()],
            ),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err(ClientError::Unreachable),
        }
    };
    match timeout(PAIRING_TOTAL_LIMIT, future).await {
        Ok(result) => result,
        Err(_) => Err(ClientError::Unreachable),
    }
}

async fn pair_attempt(
    address: &str,
    expected_fingerprint: Option<[u8; 32]>,
    code: &PairingCode,
    device_name: &str,
    expected_helper_id: Option<&Ident>,
    addresses: Vec<String>,
) -> Result<PairedHelper, ClientError> {
    let (config, verifier, rejected) = build_client_config(expected_fingerprint)?;
    let tcp = TcpStream::connect(address)
        .await
        .map_err(|_| ClientError::Unreachable)?;
    let connector = TlsConnector::from(config);
    let server_name =
        ServerName::try_from(SERVER_NAME).map_err(|_| ClientError::Protocol)?;
    let tls = connector
        .connect(server_name, tcp)
        .await
        .map_err(|_| map_tls_error(&rejected))?;
    let seen_fingerprint = verifier
        .seen_fingerprint()
        .ok_or(ClientError::Protocol)?;
    if let Some(expected) = expected_fingerprint {
        if seen_fingerprint != expected {
            return Err(ClientError::WrongCertificate);
        }
    }

    let ws_config = WebSocketConfig::default()
        .max_message_size(Some(MAX_SERVER_BYTES))
        .max_frame_size(Some(MAX_SERVER_BYTES));
    let (mut ws, _) = client_async_with_config(
        format!("ws://{SERVER_NAME}/"),
        tls,
        Some(ws_config),
    )
    .await
    .map_err(|_| ClientError::Unreachable)?;

    let proof = code.phone_proof(&seen_fingerprint);
    let message = ClientMessage::Pair {
        min_protocol: MIN_PROTOCOL_VERSION,
        max_protocol: PROTOCOL_VERSION,
        device_name: device_name.to_string(),
        proof,
    };
    let text = encode_client(&message).map_err(|_| ClientError::Protocol)?;
    ws.send(Message::Text(text.into()))
        .await
        .map_err(|_| ClientError::Unreachable)?;

    loop {
        match ws.next().await {
            Some(Ok(Message::Text(text))) => {
                let response =
                    decode_server(text.as_str()).map_err(|_| ClientError::Protocol)?;
                return finish_pair(
                    response,
                    code,
                    &seen_fingerprint,
                    expected_helper_id,
                    addresses,
                );
            }
            Some(Ok(Message::Ping(payload))) => {
                timeout(SEND_LIMIT, ws.send(Message::Pong(payload)))
                    .await
                    .map_err(|_| ClientError::Unreachable)?
                    .map_err(|_| ClientError::Unreachable)?;
            }
            Some(Ok(Message::Pong(_))) => {}
            Some(Ok(_)) | None | Some(Err(_)) => return Err(ClientError::Protocol),
        }
    }
}

fn finish_pair(
    response: ServerMessage,
    code: &PairingCode,
    seen_fingerprint: &[u8; 32],
    expected_helper_id: Option<&Ident>,
    addresses: Vec<String>,
) -> Result<PairedHelper, ClientError> {
    match response {
        ServerMessage::Refused { reason } => Err(ClientError::Refused(reason)),
        ServerMessage::Paired {
            credential,
            proof,
            helper,
            permissions,
        } => {
            if let Some(expected) = expected_helper_id {
                if &helper.id != expected {
                    return Err(ClientError::Protocol);
                }
            }
            let expected_proof = code.helper_proof(seen_fingerprint);
            if !proof.matches(&expected_proof) {
                return Err(ClientError::BadHelperProof);
            }
            Ok(PairedHelper {
                helper,
                fingerprint: *seen_fingerprint,
                addresses,
                credential,
                permissions,
            })
        }
        _ => Err(ClientError::Protocol),
    }
}

/// Connects and signs in with a paired credential, trying addresses in order.
pub async fn connect(paired: &PairedHelper) -> Result<Connection, ClientError> {
    let future = async {
        let mut last_error = ClientError::Unreachable;
        for address in &paired.addresses {
            match timeout(
                PER_ADDRESS_LIMIT,
                connect_attempt(address, paired.fingerprint, &paired.credential),
            )
            .await
            {
                Ok(Ok(connection)) => return Ok(connection),
                Ok(Err(ClientError::Unreachable)) => {
                    last_error = ClientError::Unreachable;
                }
                Ok(Err(error)) => return Err(error),
                Err(_) => {
                    last_error = ClientError::Unreachable;
                }
            }
        }
        Err(last_error)
    };
    match timeout(PAIRING_TOTAL_LIMIT, future).await {
        Ok(result) => result,
        Err(_) => Err(ClientError::Unreachable),
    }
}

async fn connect_attempt(
    address: &str,
    fingerprint: [u8; 32],
    credential: &Secret,
) -> Result<Connection, ClientError> {
    let (config, _verifier, rejected) = build_client_config(Some(fingerprint))?;
    let tcp = TcpStream::connect(address)
        .await
        .map_err(|_| ClientError::Unreachable)?;
    let connector = TlsConnector::from(config);
    let server_name =
        ServerName::try_from(SERVER_NAME).map_err(|_| ClientError::Protocol)?;
    let tls = connector
        .connect(server_name, tcp)
        .await
        .map_err(|_| map_tls_error(&rejected))?;

    let ws_config = WebSocketConfig::default()
        .max_message_size(Some(MAX_SERVER_BYTES))
        .max_frame_size(Some(MAX_SERVER_BYTES));
    let (mut ws, _) = client_async_with_config(
        format!("ws://{SERVER_NAME}/"),
        tls,
        Some(ws_config),
    )
    .await
    .map_err(|_| ClientError::Unreachable)?;

    let hello = ClientMessage::Hello {
        min_protocol: MIN_PROTOCOL_VERSION,
        max_protocol: PROTOCOL_VERSION,
        credential: credential.clone(),
        topics: Vec::new(),
    };
    let text = encode_client(&hello).map_err(|_| ClientError::Protocol)?;
    ws.send(Message::Text(text.into()))
        .await
        .map_err(|_| ClientError::Unreachable)?;

    loop {
        match ws.next().await {
            Some(Ok(Message::Text(text))) => {
                let response =
                    decode_server(text.as_str()).map_err(|_| ClientError::Protocol)?;
                return match response {
                    ServerMessage::Welcome {
                        protocol,
                        clock_ms,
                        helper,
                        modules,
                        permissions,
                    } => {
                        let local_origin = tokio::time::Instant::now();
                        let mut clock = ClockEstimate::default();
                        clock.sample(clock_ms, 0);
                        Ok(Connection {
                            ws,
                            welcome: Welcome {
                                protocol,
                                clock_ms,
                                helper,
                                modules,
                                permissions,
                            },
                            clock,
                            local_origin,
                            next_command_id: 1,
                        })
                    }
                    ServerMessage::Refused { reason } => Err(ClientError::Refused(reason)),
                    _ => Err(ClientError::Protocol),
                };
            }
            Some(Ok(Message::Ping(payload))) => {
                timeout(SEND_LIMIT, ws.send(Message::Pong(payload)))
                    .await
                    .map_err(|_| ClientError::Unreachable)?
                    .map_err(|_| ClientError::Unreachable)?;
            }
            Some(Ok(Message::Pong(_))) => {}
            Some(Ok(_)) | None | Some(Err(_)) => return Err(ClientError::Protocol),
        }
    }
}

impl Connection {
    fn local_now_ms(&self) -> u64 {
        u64::try_from(self.local_origin.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Reads the next server message, answering pings and feeding the clock estimate.
    pub async fn next(&mut self) -> Result<Option<ServerMessage>, ClientError> {
        loop {
            match self.ws.next().await {
                Some(Ok(Message::Text(text))) => {
                    let message =
                        decode_server(text.as_str()).map_err(|_| ClientError::Protocol)?;
                    return Ok(Some(message));
                }
                Some(Ok(Message::Ping(payload))) => {
                    if let Some(helper_ms) = decode_clock(payload.as_ref()) {
                        self.clock.sample(helper_ms, self.local_now_ms());
                    }
                    timeout(SEND_LIMIT, self.ws.send(Message::Pong(payload)))
                        .await
                        .map_err(|_| ClientError::Unreachable)?
                        .map_err(|_| ClientError::Unreachable)?;
                }
                Some(Ok(Message::Pong(_))) | Some(Ok(Message::Frame(_))) => {}
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return Ok(None),
                Some(Ok(Message::Binary(_))) => return Err(ClientError::Protocol),
            }
        }
    }

    /// Replaces this connection's topic subscriptions.
    pub async fn subscribe(&mut self, topics: &[Topic]) -> Result<(), ClientError> {
        let message = ClientMessage::Subscribe {
            topics: topics.to_vec(),
        };
        let text = encode_client(&message).map_err(|_| ClientError::Protocol)?;
        timeout(SEND_LIMIT, self.ws.send(Message::Text(text.into())))
            .await
            .map_err(|_| ClientError::Unreachable)?
            .map_err(|_| ClientError::Unreachable)
    }

    /// Sends a command with a deadline computed from the estimated helper clock.
    pub async fn command(
        &mut self,
        module: &Ident,
        action: &Ident,
    ) -> Result<u64, ClientError> {
        let now = self
            .clock
            .now(self.local_now_ms())
            .ok_or(ClientError::Protocol)?;
        let id = self.next_command_id;
        self.next_command_id = self.next_command_id.wrapping_add(1);
        let message = ClientMessage::Command {
            id,
            module: module.clone(),
            action: action.clone(),
            deadline_ms: now.saturating_add(COMMAND_LIFETIME_MS),
        };
        let text = encode_client(&message).map_err(|_| ClientError::Protocol)?;
        timeout(SEND_LIMIT, self.ws.send(Message::Text(text.into())))
            .await
            .map_err(|_| ClientError::Unreachable)?
            .map_err(|_| ClientError::Unreachable)?;
        Ok(id)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
        use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    use std::path::PathBuf;
    use std::sync::atomic::AtomicUsize;
    use std::sync::{Arc, Mutex as StdMutex};
    use std::time::Instant as StdInstant;

    use glance_helper_core::{
        ActionPermission, BoxFuture, Helper, HelperConfig, Module, ModuleContext,
    };
    use glance_protocol::{
        Action, ClientMessage, MAX_CLIENT_BYTES, Module as ProtocolModule, Permissions,
        RefusedReason, Topic, encode_client, encode_server,
    };
    use serde_json::{Value, json};
    use tokio::io::AsyncReadExt;
    use tokio::net::{TcpListener, TcpSocket};
    use tokio::sync::mpsc;
    use tokio::time::sleep;
    use tokio_rustls::TlsAcceptor;
    use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
    use tokio_tungstenite::accept_async_with_config;
    use tokio_tungstenite::tungstenite::Message;
    use tokio_tungstenite::client_async_with_config;

    static DIR_COUNTER: AtomicUsize = AtomicUsize::new(1);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new() -> Self {
            let mut random = [0u8; 8];
            getrandom::fill(&mut random).unwrap();
            let suffix: String = random.iter().map(|b| format!("{b:02x}")).collect();
            let n = DIR_COUNTER.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir().join(format!(
                "glance-client-test-{}-{n}-{suffix}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    #[derive(Clone)]
    struct TestControls {
        active: Arc<std::sync::atomic::AtomicBool>,
        publishes: Arc<AtomicUsize>,
        actions: Arc<StdMutex<Vec<String>>>,
        publish_tx: mpsc::UnboundedSender<(Value, u64)>,
    }

    impl TestControls {
        fn publish(&self, value: Value, ttl: Duration) {
            let ttl_ms = u64::try_from(ttl.as_millis()).unwrap();
            self.publish_tx.send((value, ttl_ms)).unwrap();
        }

        fn actions(&self) -> Vec<String> {
            match self.actions.lock() {
                Ok(guard) => guard.clone(),
                Err(poisoned) => poisoned.into_inner().clone(),
            }
        }
    }

    struct TestModule {
        info: ProtocolModule,
        controls: TestControls,
        publish_rx: tokio::sync::Mutex<mpsc::UnboundedReceiver<(Value, u64)>>,
    }

    impl TestModule {
        fn new() -> (Box<dyn Module>, TestControls) {
            let (tx, rx) = mpsc::unbounded_channel();
            let controls = TestControls {
                active: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                publishes: Arc::new(AtomicUsize::new(0)),
                actions: Arc::new(StdMutex::new(Vec::new())),
                publish_tx: tx,
            };
            let info = ProtocolModule {
                id: Ident::parse("test").unwrap(),
                topics: vec![Topic::parse("system").unwrap()],
                actions: vec![
                    Action {
                        id: Ident::parse("ping").unwrap(),
                        label: "Ping".to_string(),
                    },
                    Action {
                        id: Ident::parse("fail").unwrap(),
                        label: "Fail".to_string(),
                    },
                    Action {
                        id: Ident::parse("slow").unwrap(),
                        label: "Slow".to_string(),
                    },
                ],
            };
            let module = Self {
                info,
                controls: controls.clone(),
                publish_rx: tokio::sync::Mutex::new(rx),
            };
            (Box::new(module), controls)
        }
    }

    impl Module for TestModule {
        fn info(&self) -> ProtocolModule {
            self.info.clone()
        }

        fn action_permission(&self) -> ActionPermission {
            ActionPermission::Actions
        }

        fn run(&self, ctx: ModuleContext) -> BoxFuture<'_, ()> {
            let topic = self.info.topics[0].clone();
            let controls = self.controls.clone();
            Box::pin(async move {
                loop {
                    ctx.wanted(&topic).await;
                    controls.active.store(true, Ordering::SeqCst);
                    while ctx.is_wanted(&topic) {
                        let mut rx = self.publish_rx.lock().await;
                        tokio::select! {
                            item = rx.recv() => {
                                if let Some((value, ttl_ms)) = item {
                                    controls.publishes.fetch_add(1, Ordering::SeqCst);
                                    ctx.publish(&topic, value, Duration::from_millis(ttl_ms));
                                }
                            }
                            _ = sleep(Duration::from_millis(5)) => {}
                        }
                    }
                    controls.active.store(false, Ordering::SeqCst);
                }
            })
        }

        fn handle_action(&self, action: &Ident) -> glance_helper_core::ActionFuture<'_> {
            let controls = self.controls.clone();
            let action = action.as_str().to_string();
            Box::pin(async move {
                match action.as_str() {
                    "ping" => {
                        match controls.actions.lock() {
                            Ok(mut guard) => guard.push(action),
                            Err(poisoned) => poisoned.into_inner().push(action),
                        }
                        Ok(())
                    }
                    "fail" => Err("action failed on purpose".to_string()),
                    "slow" => {
                        sleep(Duration::from_secs(6)).await;
                        Ok(())
                    }
                    _ => Err("unknown action".to_string()),
                }
            })
        }
    }

    struct TestServer {
        dir: TempDir,
        handle: glance_helper_core::HelperHandle,
        addr: String,
    }

    async fn start_server_with_dir(
        dir: TempDir,
        modules: Vec<Box<dyn Module>>,
        max_signed_in: usize,
        max_pending: usize,
        max_pending_per_peer: usize,
    ) -> TestServer {
        let config = HelperConfig {
            data_dir: dir.path.clone(),
            name: "Test helper".to_string(),
            version: "0.1.0".to_string(),
            listen: vec!["127.0.0.1:0".parse().unwrap()],
            max_signed_in,
            max_pending,
            max_pending_per_peer,
        };
        let handle = Helper::start(config, modules).await.unwrap();
        let addr = handle.local_addrs()[0].to_string();
        TestServer { dir, handle, addr }
    }

    async fn start_server() -> (TestServer, TestControls) {
        let (module, controls) = TestModule::new();
        let server = start_server_with_dir(TempDir::new(), vec![module], 32, 32, 4).await;
        (server, controls)
    }

    impl TestServer {
        fn open_pairing(&self, permissions: Permissions) -> glance_helper_core::PairingHandle {
            self.handle
                .open_pairing(permissions, vec![self.addr.clone()])
                .unwrap()
        }

        async fn into_dir(self) -> TempDir {
            let TestServer { dir, handle, .. } = self;
            handle.shutdown().await;
            dir
        }
    }

    fn view_only() -> Permissions {
        Permissions {
            view: true,
            media: false,
            actions: false,
        }
    }

    fn view_actions() -> Permissions {
        Permissions {
            view: true,
            media: false,
            actions: true,
        }
    }

    fn topic() -> Topic {
        Topic::parse("system").unwrap()
    }

    async fn wait_until<F: Fn() -> bool>(predicate: F) {
        let start = StdInstant::now();
        while !predicate() {
            assert!(start.elapsed() < Duration::from_secs(3), "condition timed out");
            sleep(Duration::from_millis(5)).await;
        }
    }

    async fn pair_with_code(
        server: &TestServer,
        permissions: Permissions,
        name: &str,
    ) -> (PairedHelper, glance_helper_core::PairingHandle) {
        let handle = server.open_pairing(permissions);
        let code = handle.offer().code.display();
        let paired = pair_typed(&server.addr, &code, name).await.unwrap();
        (paired, handle)
    }

    async fn next_update(connection: &mut Connection) -> ServerMessage {
        let start = StdInstant::now();
        loop {
            assert!(start.elapsed() < Duration::from_secs(2), "update timed out");
            match tokio::time::timeout(Duration::from_millis(200), connection.next())
                .await
            {
                Ok(Ok(Some(message @ ServerMessage::Update { .. }))) => return message,
                Ok(Ok(Some(_))) => continue,
                Ok(Ok(None)) => panic!("connection closed while waiting for update"),
                Ok(Err(error)) => panic!("connection error: {error}"),
                Err(_) => continue,
            }
        }
    }

    async fn next_result(connection: &mut Connection) -> (u64, Option<String>) {
        let start = StdInstant::now();
        loop {
            assert!(start.elapsed() < Duration::from_secs(8), "result timed out");
            match connection.next().await.unwrap() {
                Some(ServerMessage::Result { id, error }) => return (id, error),
                Some(_) => continue,
                None => panic!("connection closed while waiting for result"),
            }
        }
    }

    #[tokio::test]
    async fn qr_pair_connect_and_receive_update() {
        let (server, controls) = start_server().await;
        let pairing = server.open_pairing(view_only());
        let offer = pairing.offer().clone();
        let uri = offer.to_uri().unwrap();
        let parsed = PairingOffer::parse(&uri).unwrap();
        let paired = pair(&parsed, "Test phone").await.unwrap();
        assert_eq!(paired.helper.id, offer.helper_id);
        assert_eq!(paired.helper.name, "Test helper");
        assert_eq!(paired.fingerprint, server.handle.fingerprint());
        assert_eq!(paired.addresses, offer.addresses);
        assert!(paired.permissions.view);

        let mut connection = connect(&paired).await.unwrap();
        assert_eq!(connection.welcome.protocol, 1);
        assert_eq!(connection.welcome.helper.id, offer.helper_id);
        assert_eq!(connection.welcome.modules.len(), 1);
        assert_eq!(connection.welcome.modules[0].id.as_str(), "test");

        connection.subscribe(&[topic()]).await.unwrap();
        wait_until(|| controls.active.load(Ordering::SeqCst)).await;
        controls.publish(json!({"value": 1}), Duration::from_millis(1234));
        wait_until(|| controls.publishes.load(Ordering::SeqCst) >= 1).await;
        let first = next_update(&mut connection).await;
        match first {
            ServerMessage::Update {
                topic: t, value, ttl_ms, ..
            } => {
                assert_eq!(t.as_str(), "system");
                assert_eq!(value, json!({"value": 1}));
                assert_eq!(ttl_ms, 1234);
            }
            _ => panic!("expected update"),
        }

        // Unsubscribe, age the stored value, then subscribe again to see true age.
        connection.subscribe(&[]).await.unwrap();
        sleep(Duration::from_millis(120)).await;
        connection.subscribe(&[topic()]).await.unwrap();
        let second = next_update(&mut connection).await;
        match second {
            ServerMessage::Update {
                age_ms,
                ttl_ms,
                value,
                ..
            } => {
                assert_eq!(value, json!({"value": 1}));
                assert_eq!(ttl_ms, 1234);
                assert!(age_ms >= 100, "expected age >= 100ms, got {age_ms}");
                assert!(age_ms < 1000, "expected age < 1s, got {age_ms}");
            }
            _ => panic!("expected update"),
        }
        drop(connection);
        server.handle.shutdown().await;
    }

    #[tokio::test]
    async fn typed_pair_works_and_mitm_fails_without_storing() {
        let (server, _controls) = start_server().await;
        let pairing = server.open_pairing(view_only());
        let code = pairing.offer().code.display();
        let paired = pair_typed(&server.addr, &code, "Test phone").await.unwrap();
        assert_eq!(paired.helper.id, server.handle.status().id);
        assert_eq!(paired.fingerprint, server.handle.fingerprint());
        assert_eq!(server.handle.devices().unwrap().len(), 1);

        // Now open another code and put a TLS man in the middle in front of the helper.
        let real_pairing = server.open_pairing(view_only());
        let real_code = real_pairing.offer().code.clone();
        let mitm_cert = make_cert();
        let acceptor = server_acceptor(&mitm_cert);
        let real_addr = server.addr.clone();
        let (mitm_addr, mitm_task) = spawn_fake_server(acceptor, move |mut ws| async move {
            let Some(Ok(Message::Text(text))) = ws.next().await else {
                return;
            };
            let (config, _verifier, _rejected) = build_client_config(None).unwrap();
            let tcp = TcpStream::connect(&real_addr).await.unwrap();
            let tls = TlsConnector::from(config)
                .connect(ServerName::try_from(SERVER_NAME).unwrap(), tcp)
                .await
                .unwrap();
            let ws_config = WebSocketConfig::default()
                .max_message_size(Some(MAX_SERVER_BYTES))
                .max_frame_size(Some(MAX_SERVER_BYTES));
            let (mut real_ws, _) = client_async_with_config(
                format!("ws://{SERVER_NAME}/"),
                tls,
                Some(ws_config),
            )
            .await
            .unwrap();
            real_ws.send(Message::Text(text)).await.unwrap();
            loop {
                match real_ws.next().await {
                    Some(Ok(Message::Text(response))) => {
                        ws.send(Message::Text(response)).await.unwrap();
                        break;
                    }
                    Some(Ok(_)) => continue,
                    _ => break,
                }
            }
        })
        .await;

        let result = pair_typed(&mitm_addr, &real_code.display(), "Test phone").await;
        assert!(result.is_err(), "MITM typed pairing must fail");
        mitm_task.abort();
        assert_eq!(server.handle.devices().unwrap().len(), 1);
        drop(real_pairing);
        server.handle.shutdown().await;
    }

    #[tokio::test]
    async fn fake_helper_without_code_is_refused_by_client() {
        let cert = make_cert();
        let acceptor = server_acceptor(&cert);
        let (addr, task) = spawn_fake_server(acceptor, |mut ws| async move {
            let Some(Ok(Message::Text(_text))) = ws.next().await else {
                return;
            };
            let response = ServerMessage::Paired {
                credential: Secret::from_bytes([0x33; 32]),
                proof: glance_protocol::Proof::from_bytes([0u8; 32]),
                helper: glance_protocol::HelperInfo {
                    id: Ident::parse("hfake").unwrap(),
                    name: "Fake helper".to_string(),
                    version: "0.1.0".to_string(),
                },
                permissions: view_only(),
            };
            ws.send(Message::Text(encode_server(&response).unwrap().into()))
                .await
                .unwrap();
        })
        .await;
        let code = PairingCode::from_random(12345).display();
        let error = pair_typed(&addr, &code, "Test phone").await.unwrap_err();
        assert_eq!(error, ClientError::BadHelperProof);
        task.abort();
    }

    #[tokio::test]
    async fn wrong_certificate_refused_at_pairing_and_connect() {
        let (server, _controls) = start_server().await;
        let mut pairing = server.open_pairing(view_only());
        let offer = pairing.offer().clone();
        let mut bad_offer = offer.clone();
        bad_offer.fingerprint[0] ^= 0xff;
        let error = pair(&bad_offer, "Test phone").await.unwrap_err();
        assert_eq!(error, ClientError::WrongCertificate);
        assert!(server.handle.devices().unwrap().is_empty());
        // Code is still open, so the helper never received the proof.
        assert!(
            tokio::time::timeout(Duration::from_millis(100), pairing.wait())
                .await
                .is_err()
        );

        let paired = pair(&offer, "Test phone").await.unwrap();
        let mut bad_paired = paired.clone();
        bad_paired.fingerprint[0] ^= 0xff;
        let error = connect(&bad_paired).await.err().unwrap();
        assert_eq!(error, ClientError::WrongCertificate);
        assert_eq!(server.handle.status().connected_phones, 0);
        // Right certificate still works afterwards.
        let connection = connect(&paired).await.unwrap();
        assert_eq!(server.handle.status().connected_phones, 1);
        drop(connection);
        server.handle.shutdown().await;
    }

    #[tokio::test]
    async fn right_certificate_with_wrong_private_key_refused() {
        let cert_a = make_cert();
        let cert_b = make_cert();
        let acceptor = mismatch_acceptor(&cert_a, &cert_b);
        let (addr, task) = spawn_fake_server(acceptor, |_ws| async {}).await;
        let offer = PairingOffer {
            helper_id: Ident::parse("h0123456789abcdef").unwrap(),
            name: "Test helper".to_string(),
            addresses: vec![addr],
            fingerprint: cert_a.fingerprint,
            code: PairingCode::from_random(99),
        };
        let error = pair(&offer, "Test phone").await.unwrap_err();
        assert_eq!(error, ClientError::WrongCertificate);
        task.abort();
    }

    #[tokio::test]
    async fn code_states_and_rate_limits() {
        let (server, _controls) = start_server().await;

        // Used code -> no code open.
        let pairing = server.open_pairing(view_only());
        let code = pairing.offer().code.clone();
        let _paired = pair_typed(&server.addr, &code.display(), "Test phone")
            .await
            .unwrap();
        let again = pair_typed(&server.addr, &code.display(), "Test phone")
            .await
            .unwrap_err();
        assert_eq!(again, ClientError::Refused(RefusedReason::PairingClosed));

        // Replaced code invalidates the old handle with Replaced outcome.
        let mut first = server.open_pairing(view_only());
        let second = server.open_pairing(view_only());
        let outcome = tokio::time::timeout(Duration::from_secs(1), first.wait())
            .await
            .unwrap();
        assert_eq!(outcome, glance_helper_core::PairingOutcome::Replaced);
        let old_code = first.offer().code.clone();
        let old_result = pair_typed(&server.addr, &old_code.display(), "Test phone")
            .await
            .unwrap_err();
        assert!(matches!(
            old_result,
            ClientError::Refused(RefusedReason::BadPairingCode)
        ));
        let new_code = second.offer().code.clone();
        let _new_paired = pair_typed(&server.addr, &new_code.display(), "Second phone")
            .await
            .unwrap();

        // Five wrong tries block 127.0.0.1, but 127.0.0.2 can still pair; new code unblocks.
        let third = server.open_pairing(view_only());
        let third_code = third.offer().code.clone();
        let wrong_code = PairingCode::from_random(0).display();
        for _ in 0..5 {
            let error = pair_typed(&server.addr, &wrong_code, "Test phone")
                .await
                .unwrap_err();
            assert_eq!(error, ClientError::Refused(RefusedReason::BadPairingCode));
        }
        let blocked = pair_typed(&server.addr, &third_code.display(), "Test phone")
            .await
            .unwrap_err();
        assert_eq!(blocked, ClientError::Refused(RefusedReason::BadPairingCode));
        let other_response = raw_pair_response(
            Some(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2))),
            &server.addr,
            &third_code,
            "Other phone",
        )
        .await;
        assert!(matches!(other_response, ServerMessage::Paired { .. }));

        let fourth = server.open_pairing(view_only());
        let fourth_code = fourth.offer().code.clone();
        let unblocked = pair_typed(&server.addr, &fourth_code.display(), "New phone")
            .await
            .unwrap();
        assert_eq!(unblocked.helper.id, server.handle.status().id);

        // Cancelled code.
        let mut cancelled = server.open_pairing(view_only());
        let cancelled_code = cancelled.offer().code.clone();
        cancelled.cancel();
        let error = pair_typed(&server.addr, &cancelled_code.display(), "Test phone")
            .await
            .unwrap_err();
        assert_eq!(error, ClientError::Refused(RefusedReason::PairingClosed));

        // Two phones with the same code at the same time: exactly one wins.
        let race = server.open_pairing(view_only());
        let race_code = race.offer().code.display().to_string();
        let (a, b) = tokio::join!(
            pair_typed(&server.addr, &race_code, "Phone A"),
            pair_typed(&server.addr, &race_code, "Phone B")
        );
        let wins = [a.is_ok(), b.is_ok()].into_iter().filter(|ok| *ok).count();
        assert_eq!(wins, 1);
        drop(third);
        drop(fourth);
        server.handle.shutdown().await;
    }

    #[tokio::test]
    async fn revoke_closes_connection_and_survives_restart() {
        let dir = TempDir::new();
        let (module, _controls) = TestModule::new();
        let server = start_server_with_dir(dir, vec![module], 32, 32, 4).await;
        let (phone_a, _) = pair_with_code(&server, view_only(), "Phone A").await;
        let (phone_b, _) = pair_with_code(&server, view_only(), "Phone B").await;
        let id_a = server
            .handle
            .devices()
            .unwrap()
            .into_iter()
            .find(|phone| phone.name == "Phone A")
            .unwrap()
            .id;

        let mut conn_a = connect(&phone_a).await.unwrap();
        let conn_b = connect(&phone_b).await.unwrap();
        assert_eq!(server.handle.status().connected_phones, 2);
        assert!(server.handle.revoke(&id_a).await.unwrap());
        assert!(!server.handle.revoke(&id_a).await.unwrap());
        let closed = tokio::time::timeout(Duration::from_secs(2), conn_a.next())
            .await
            .unwrap()
            .unwrap();
        assert!(closed.is_none());

        let refused = connect(&phone_a).await.err().unwrap();
        assert_eq!(refused, ClientError::Refused(RefusedReason::BadCredential));
        drop(conn_b);

        let dir = server.into_dir().await;
        let (module, _controls) = TestModule::new();
        let server = start_server_with_dir(dir, vec![module], 32, 32, 4).await;
        assert_eq!(server.handle.fingerprint(), phone_a.fingerprint);
        assert_eq!(server.handle.status().id, phone_a.helper.id);
        assert_eq!(server.handle.status().id, server.handle.status().id);
        let mut phone_b_restarted = phone_b.clone();
        phone_b_restarted.addresses = vec![server.addr.clone()];
        let conn_b = connect(&phone_b_restarted).await.unwrap();
        assert_eq!(conn_b.welcome.helper.id, phone_b.helper.id);
        let mut phone_a_restarted = phone_a.clone();
        phone_a_restarted.addresses = vec![server.addr.clone()];
        let refused = connect(&phone_a_restarted).await.err().unwrap();
        assert_eq!(refused, ClientError::Refused(RefusedReason::BadCredential));
        drop(conn_b);
        server.handle.shutdown().await;
    }

    #[tokio::test]
    async fn damaged_state_is_error_and_unchanged() {
        let dir = TempDir::new();
        let config = HelperConfig::new(
            dir.path.clone(),
            "Test helper",
            vec!["127.0.0.1:0".parse().unwrap()],
        );
        let handle = Helper::start(config, Vec::new()).await.unwrap();
        handle.shutdown().await;
        let state_path = dir.path.join("helper.json");
        let damaged = b"{not json".to_vec();
        std::fs::write(&state_path, &damaged).unwrap();
        let config = HelperConfig::new(
            dir.path.clone(),
            "Test helper",
            vec!["127.0.0.1:0".parse().unwrap()],
        );
        assert!(Helper::start(config, Vec::new()).await.is_err());
        assert_eq!(std::fs::read(&state_path).unwrap(), damaged);
    }

    #[tokio::test]
    async fn collector_pauses_without_subscribers() {
        let (server, controls) = start_server().await;
        let (paired, _) = pair_with_code(&server, view_only(), "Test phone").await;
        sleep(Duration::from_millis(80)).await;
        assert!(!controls.active.load(Ordering::SeqCst));
        assert_eq!(controls.publishes.load(Ordering::SeqCst), 0);

        let mut connection = connect(&paired).await.unwrap();
        connection.subscribe(&[topic()]).await.unwrap();
        wait_until(|| controls.active.load(Ordering::SeqCst)).await;
        controls.publish(json!({"live": true}), Duration::from_secs(5));
        let _ = next_update(&mut connection).await;
        assert!(controls.publishes.load(Ordering::SeqCst) >= 1);
        drop(connection);
        wait_until(|| !controls.active.load(Ordering::SeqCst)).await;
        let count = controls.publishes.load(Ordering::SeqCst);
        controls.publish(json!({"after": true}), Duration::from_secs(5));
        sleep(Duration::from_millis(120)).await;
        assert_eq!(controls.publishes.load(Ordering::SeqCst), count);
        server.handle.shutdown().await;
    }

    #[tokio::test]
    async fn commands_behaviour() {
        let (server, controls) = start_server().await;
        let (paired, _) = pair_with_code(&server, view_actions(), "Test phone").await;
        let mut connection = connect(&paired).await.unwrap();
        let module_id = Ident::parse("test").unwrap();
        let ping = Ident::parse("ping").unwrap();

        let id = connection.command(&module_id, &ping).await.unwrap();
        let (result_id, error) = next_result(&mut connection).await;
        assert_eq!(result_id, id);
        assert_eq!(error, None);
        assert_eq!(controls.actions(), vec!["ping".to_string()]);

        let fail = Ident::parse("fail").unwrap();
        let id = connection.command(&module_id, &fail).await.unwrap();
        let (result_id, error) = next_result(&mut connection).await;
        assert_eq!(result_id, id);
        assert_eq!(error.as_deref(), Some("action failed on purpose"));

        let missing_module = Ident::parse("missing").unwrap();
        let id = connection
            .command(&missing_module, &ping)
            .await
            .unwrap();
        let (result_id, error) = next_result(&mut connection).await;
        assert_eq!(result_id, id);
        assert_eq!(error.as_deref(), Some("unknown module"));

        let missing_action = Ident::parse("missing_action").unwrap();
        let id = connection
            .command(&module_id, &missing_action)
            .await
            .unwrap();
        let (result_id, error) = next_result(&mut connection).await;
        assert_eq!(result_id, id);
        assert_eq!(error.as_deref(), Some("unknown action"));

        // Expired and too-far deadlines need raw deadlines.
        let now = connection
            .clock
            .now(connection.local_now_ms())
            .unwrap();
        let id = raw_command(&mut connection, module_id.clone(), ping.clone(), now.saturating_sub(1))
            .await;
        let (result_id, error) = next_result(&mut connection).await;
        assert_eq!(result_id, id);
        assert_eq!(error.as_deref(), Some("command expired"));
        let far = now + glance_protocol::COMMAND_LIFETIME_MS
            + glance_protocol::DEADLINE_SLACK_MS
            + 5_000;
        let id = raw_command(&mut connection, module_id.clone(), ping.clone(), far).await;
        let (result_id, error) = next_result(&mut connection).await;
        assert_eq!(result_id, id);
        assert_eq!(error.as_deref(), Some("deadline too far ahead"));

        // Slow handler times out after 5 s.
        let slow = Ident::parse("slow").unwrap();
        let start = StdInstant::now();
        let id = connection.command(&module_id, &slow).await.unwrap();
        let (result_id, error) = next_result(&mut connection).await;
        assert_eq!(result_id, id);
        assert_eq!(error.as_deref(), Some("command timed out"));
        assert!(start.elapsed() >= Duration::from_secs(4));
        assert!(start.elapsed() < Duration::from_secs(8));
        drop(connection);

        let (no_perms, _) = pair_with_code(&server, view_only(), "View only").await;
        let mut connection = connect(&no_perms).await.unwrap();
        let id = connection.command(&module_id, &ping).await.unwrap();
        let (result_id, error) = next_result(&mut connection).await;
        assert_eq!(result_id, id);
        assert_eq!(error.as_deref(), Some("permission denied"));
        drop(connection);
        server.handle.shutdown().await;
    }

    #[tokio::test]
    async fn connection_limits_and_bad_first_messages() {
        let (module, _controls) = TestModule::new();
        let server = start_server_with_dir(TempDir::new(), vec![module], 4, 2, 1).await;
        let (phone_a, _) = pair_with_code(&server, view_only(), "Phone A").await;
        let (phone_b, _) = pair_with_code(&server, view_only(), "Phone B").await;

        let connection_a = connect(&phone_a).await.unwrap();
        let addr: SocketAddr = server.addr.parse().unwrap();
        let mut silent1 = TcpStream::connect(addr).await.unwrap();
        sleep(Duration::from_millis(60)).await;
        let mut silent2 = TcpStream::connect(addr).await.unwrap();
        sleep(Duration::from_millis(60)).await;
        let mut silent_buf = [0u8; 1];
        // The second silent connection evicted the first because of the per-peer limit.
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), silent1.read(&mut silent_buf))
                .await
                .unwrap()
                .unwrap_or(0),
            0
        );
        let connection_b = connect(&phone_b).await.unwrap();
        assert_eq!(server.handle.status().connected_phones, 2);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), silent2.read(&mut silent_buf))
                .await
                .unwrap()
                .unwrap_or(0),
            0
        );

        // Wrong credential is refused and a second message gets no answer.
        let mut ws = raw_ws(&server.addr, server.handle.fingerprint()).await;
        let hello = ClientMessage::Hello {
            min_protocol: 1,
            max_protocol: 1,
            credential: Secret::from_bytes([0x55; 32]),
            topics: Vec::new(),
        };
        ws.send(Message::Text(encode_client(&hello).unwrap().into()))
            .await
            .unwrap();
        let refused = read_text(&mut ws).await;
        assert!(matches!(
            refused,
            ServerMessage::Refused {
                reason: RefusedReason::BadCredential
            }
        ));
        let _ = ws
            .send(Message::Text(
                encode_client(&ClientMessage::Subscribe { topics: Vec::new() }).unwrap().into(),
            ))
            .await;
        let second = tokio::time::timeout(Duration::from_millis(500), ws.next()).await;
        match second {
            Ok(Some(Ok(Message::Text(_)))) => panic!("unexpected answer after refused"),
            _ => {}
        }

        // Oversized first message closes.
        let mut ws = raw_ws(&server.addr, server.handle.fingerprint()).await;
        let oversized = "x".repeat(MAX_CLIENT_BYTES + 1);
        let _ = ws.send(Message::Text(oversized.into())).await;
        let next = tokio::time::timeout(Duration::from_millis(1000), ws.next()).await;
        match next {
            Ok(Some(Ok(Message::Text(_)))) => panic!("oversized message was answered"),
            _ => {}
        }

        // Binary first message closes.
        let mut ws = raw_ws(&server.addr, server.handle.fingerprint()).await;
        ws.send(Message::Binary(vec![1, 2, 3].into())).await.unwrap();
        let next = tokio::time::timeout(Duration::from_millis(1000), ws.next()).await;
        match next {
            Ok(Some(Ok(Message::Text(_)))) => panic!("binary message was answered"),
            _ => {}
        }

        drop(connection_a);
        drop(connection_b);
        server.handle.shutdown().await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn captured_logs_contain_no_secrets() {
        #[derive(Clone, Default)]
        struct Capture(Arc<StdMutex<Vec<u8>>>);
        impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
            type Writer = CaptureWriter;
            fn make_writer(&'a self) -> Self::Writer {
                CaptureWriter(self.0.clone())
            }
        }
        struct CaptureWriter(Arc<StdMutex<Vec<u8>>>);
        impl std::io::Write for CaptureWriter {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                match self.0.lock() {
                    Ok(mut guard) => guard.extend_from_slice(buf),
                    Err(poisoned) => poisoned.into_inner().extend_from_slice(buf),
                }
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let capture = Capture::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(capture.clone())
            .with_ansi(false)
            .with_max_level(tracing::level_filters::LevelFilter::TRACE)
            .finish();
        tracing::subscriber::set_global_default(subscriber).unwrap();

        let (server, _controls) = start_server().await;
        let pairing = server.open_pairing(view_only());
        let offer = pairing.offer().clone();
        let phone_proof = offer.code.phone_proof(&offer.fingerprint);
        let helper_proof = offer.code.helper_proof(&offer.fingerprint);
        let paired = pair(&offer, "Test phone").await.unwrap();
        let phone_id = server.handle.devices().unwrap()[0].id.clone();
        let credential_text = serde_json::to_string(&paired.credential).unwrap();
        let credential_text = credential_text.trim_matches('"').to_string();
        let proof_text = serde_json::to_string(&helper_proof).unwrap();
        let proof_text = proof_text.trim_matches('"').to_string();
        server.handle.shutdown().await;

        let logs = match capture.0.lock() {
            Ok(guard) => String::from_utf8_lossy(&guard).to_string(),
            Err(poisoned) => String::from_utf8_lossy(&poisoned.into_inner()).to_string(),
        };
        assert!(
            logs.contains("phone paired") && logs.contains(phone_id.as_str()),
            "logs were not captured: {logs}"
        );
        let dashed = offer.code.display();
        let plain = dashed.replace('-', "");
        assert!(!logs.contains(&dashed));
        assert!(!logs.contains(&plain));
        assert!(!logs.contains(&credential_text));
        assert!(!logs.contains(&proof_text));
        let phone_debug = format!("{phone_proof:?}");
        assert!(!logs.contains(&phone_debug));
    }

    // ---- Test helpers ----

    type ServerWs = WebSocketStream<tokio_rustls::server::TlsStream<TcpStream>>;

    struct TestCert {
        cert_der: Vec<u8>,
        key_der: Vec<u8>,
        fingerprint: [u8; 32],
    }

    fn make_cert() -> TestCert {
        let generated = rcgen::generate_simple_self_signed(vec!["helper.example".to_string()])
            .unwrap();
        let cert_der = generated.cert.der().to_vec();
        let key_der = generated.signing_key.serialize_der();
        let digest = Sha256::digest(&cert_der);
        let mut fingerprint = [0u8; 32];
        fingerprint.copy_from_slice(&digest);
        TestCert {
            cert_der,
            key_der,
            fingerprint,
        }
    }

    fn server_acceptor(cert: &TestCert) -> TlsAcceptor {
        let provider = crate::ring_provider();
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![rustls::pki_types::CertificateDer::from(cert.cert_der.clone())],
                rustls::pki_types::PrivateKeyDer::Pkcs8(
                    rustls::pki_types::PrivatePkcs8KeyDer::from(cert.key_der.clone()),
                ),
            )
            .unwrap();
        TlsAcceptor::from(Arc::new(config))
    }

    fn mismatch_acceptor(cert_a: &TestCert, cert_b: &TestCert) -> TlsAcceptor {
        use rustls::server::{ClientHello, ResolvesServerCert};
        use rustls::sign::CertifiedKey;

        #[derive(Debug)]
        struct FixedCert(Arc<CertifiedKey>);
        impl ResolvesServerCert for FixedCert {
            fn resolve(&self, _client_hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
                Some(Arc::clone(&self.0))
            }
        }

        let provider = crate::ring_provider();
        let key = provider
            .key_provider
            .load_private_key(rustls::pki_types::PrivateKeyDer::Pkcs8(
                rustls::pki_types::PrivatePkcs8KeyDer::from(cert_b.key_der.clone()),
            ))
            .unwrap();
        let certified = Arc::new(CertifiedKey::new(
            vec![rustls::pki_types::CertificateDer::from(cert_a.cert_der.clone())],
            key,
        ));
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(FixedCert(certified)));
        TlsAcceptor::from(Arc::new(config))
    }

    async fn spawn_fake_server<F, Fut>(
        acceptor: TlsAcceptor,
        handler: F,
    ) -> (String, tokio::task::JoinHandle<()>)
    where
        F: FnOnce(ServerWs) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let task = tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                if let Ok(tls) = acceptor.accept(stream).await {
                    let config = WebSocketConfig::default()
                        .max_message_size(Some(MAX_CLIENT_BYTES))
                        .max_frame_size(Some(MAX_CLIENT_BYTES));
                    if let Ok(ws) = accept_async_with_config(tls, Some(config)).await {
                        handler(ws).await;
                    }
                }
            }
        });
        (addr, task)
    }

    async fn raw_ws(
        address: &str,
        fingerprint: [u8; 32],
    ) -> WebSocketStream<TlsStream<TcpStream>> {
        let (config, _verifier, _rejected) = build_client_config(Some(fingerprint)).unwrap();
        let tcp = TcpStream::connect(address).await.unwrap();
        let tls = TlsConnector::from(config)
            .connect(ServerName::try_from(SERVER_NAME).unwrap(), tcp)
            .await
            .unwrap();
        let ws_config = WebSocketConfig::default()
            .max_message_size(Some(MAX_SERVER_BYTES))
            .max_frame_size(Some(MAX_SERVER_BYTES));
        let (ws, _) =
            client_async_with_config(format!("ws://{SERVER_NAME}/"), tls, Some(ws_config))
                .await
                .unwrap();
        ws
    }

    async fn read_text(
        ws: &mut WebSocketStream<TlsStream<TcpStream>>,
    ) -> ServerMessage {
        let start = StdInstant::now();
        loop {
            assert!(start.elapsed() < Duration::from_secs(2));
            match ws.next().await {
                Some(Ok(Message::Text(text))) => {
                    return decode_server(text.as_str()).unwrap();
                }
                Some(Ok(Message::Ping(payload))) => {
                    ws.send(Message::Pong(payload)).await.unwrap();
                }
                Some(Ok(_)) => continue,
                other => panic!("unexpected websocket frame: {other:?}"),
            }
        }
    }

    async fn raw_pair_response(
        source: Option<IpAddr>,
        address: &str,
        code: &PairingCode,
        device_name: &str,
    ) -> ServerMessage {
        let (config, verifier, _rejected) = build_client_config(None).unwrap();
        let tcp = match source {
            Some(ip) => {
                let socket = TcpSocket::new_v4().unwrap();
                socket
                    .bind(SocketAddr::new(ip, 0))
                    .unwrap();
                socket.connect(address.parse().unwrap()).await.unwrap()
            }
            None => TcpStream::connect(address).await.unwrap(),
        };
        let tls = TlsConnector::from(config)
            .connect(ServerName::try_from(SERVER_NAME).unwrap(), tcp)
            .await
            .unwrap();
        let seen = verifier.seen_fingerprint().unwrap();
        let ws_config = WebSocketConfig::default()
            .max_message_size(Some(MAX_SERVER_BYTES))
            .max_frame_size(Some(MAX_SERVER_BYTES));
        let (mut ws, _) =
            client_async_with_config(format!("ws://{SERVER_NAME}/"), tls, Some(ws_config))
                .await
                .unwrap();
        let pair = ClientMessage::Pair {
            min_protocol: MIN_PROTOCOL_VERSION,
            max_protocol: PROTOCOL_VERSION,
            device_name: device_name.to_string(),
            proof: code.phone_proof(&seen),
        };
        ws.send(Message::Text(encode_client(&pair).unwrap().into()))
            .await
            .unwrap();
        read_text(&mut ws).await
    }

    async fn raw_command(
        connection: &mut Connection,
        module: Ident,
        action: Ident,
        deadline_ms: u64,
    ) -> u64 {
        let id = connection.next_command_id;
        connection.next_command_id += 1;
        let message = ClientMessage::Command {
            id,
            module,
            action,
            deadline_ms,
        };
        connection
            .ws
            .send(Message::Text(encode_client(&message).unwrap().into()))
            .await
            .unwrap();
        id
    }
}
