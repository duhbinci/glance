//! One-time pairing codes, outcome handles and per-address refusal limits.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use glance_protocol::{Ident, PairingCode, PairingError, PairingOffer, Permissions, Proof};
use thiserror::Error;
use tokio::sync::watch;
use tokio::time::Instant;

/// How long a pairing code stays open.
pub const PAIRING_LIFETIME: Duration = Duration::from_secs(120);
/// Wrong proofs allowed from one peer address before it is ignored until a new code.
pub const MAX_WRONG_TRIES: u32 = 5;
/// Maximum peer addresses remembered for wrong-try counts.
pub const MAX_REMEMBERED_ADDRESSES: usize = 256;
/// Maximum proof checks per second from unknown addresses when memory is full.
pub const UNKNOWN_CHECKS_PER_SECOND: u32 = 20;

/// Error opening a new pairing code.
#[derive(Debug, Error)]
pub enum PairingOpenError {
    /// Address or helper identity is not a valid offer.
    #[error("invalid pairing offer: {0}")]
    InvalidOffer(PairingError),
    /// System random source failed.
    #[error("system random source failed")]
    Random,
    /// Internal lock failed.
    #[error("internal pairing lock failed")]
    Lock,
}

/// Result of trying to pair with an open code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairingOutcome {
    /// The code is still waiting for a phone.
    Pending,
    /// A phone paired successfully.
    Paired {
        /// Name the phone provided.
        name: String,
        /// Permissions granted by the open code.
        permissions: Permissions,
        /// Whether the phone may receive provisioned secrets.
        provision: bool,
    },
    /// The two-minute lifetime passed.
    Expired,
    /// Another code was opened.
    Replaced,
    /// The handle was cancelled or dropped.
    Cancelled,
}

/// Why a pairing proof was not accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairFailure {
    /// No code is open: used, expired or replaced.
    PairingClosed,
    /// The proof did not match, or this address is temporarily ignored.
    BadCode,
}

/// A claimed pairing after the proof matched under the lock.
#[derive(Debug)]
pub struct PairingClaim {
    sender: watch::Sender<PairingOutcome>,
    /// Proof the helper sends back for its own certificate.
    pub helper_proof: Proof,
    /// Permissions the new phone receives.
    pub permissions: Permissions,
    /// Whether the new phone may receive provisioned secrets.
    pub provision: bool,
}

impl PairingClaim {
    /// Marks the pairing successful after the phone is safely saved.
    pub fn complete(self, name: String) {
        let permissions = self.permissions;
        let provision = self.provision;
        self.sender.send_replace(PairingOutcome::Paired {
            name,
            permissions,
            provision,
        });
    }

    /// Marks a claimed pairing cancelled when saving the phone failed.
    pub fn abort(self) {
        self.sender.send_replace(PairingOutcome::Cancelled);
    }
}

struct OpenEntry {
    generation: u64,
    deadline: Instant,
    code: PairingCode,
    permissions: Permissions,
    provision: bool,
    sender: watch::Sender<PairingOutcome>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum PeerKey {
    V4([u8; 4]),
    V6([u8; 8]),
}

impl PeerKey {
    fn from_ip(ip: IpAddr) -> Self {
        match ip {
            IpAddr::V4(addr) => Self::V4(addr.octets()),
            IpAddr::V6(addr) => {
                let octets = addr.octets();
                let mut prefix = [0u8; 8];
                prefix.copy_from_slice(&octets[..8]);
                Self::V6(prefix)
            }
        }
    }
}

struct RateState {
    failures: HashMap<PeerKey, u32>,
    window_start: Option<Instant>,
    unknown_checks: u32,
}

impl RateState {
    fn new() -> Self {
        Self {
            failures: HashMap::new(),
            window_start: None,
            unknown_checks: 0,
        }
    }

    fn reset(&mut self) {
        self.failures.clear();
        self.window_start = None;
        self.unknown_checks = 0;
    }

    fn allow_unknown_check(&mut self, now: Instant) -> bool {
        match self.window_start {
            Some(start) if now.duration_since(start) < Duration::from_secs(1) => {
                if self.unknown_checks >= UNKNOWN_CHECKS_PER_SECOND {
                    return false;
                }
                self.unknown_checks += 1;
                true
            }
            _ => {
                self.window_start = Some(now);
                self.unknown_checks = 1;
                true
            }
        }
    }
}

struct Inner {
    next_generation: u64,
    open: Option<OpenEntry>,
    rate: RateState,
}

/// Manages the one open pairing code and remembers wrong tries.
pub struct PairingManager {
    helper_id: Ident,
    name: String,
    fingerprint: [u8; 32],
    inner: Arc<Mutex<Inner>>,
}

impl PairingManager {
    /// Creates a pairing manager for one helper identity.
    pub fn new(helper_id: Ident, name: String, fingerprint: [u8; 32]) -> Self {
        Self {
            helper_id,
            name,
            fingerprint,
            inner: Arc::new(Mutex::new(Inner {
                next_generation: 1,
                open: None,
                rate: RateState::new(),
            })),
        }
    }

    /// Returns the helper id used in offers.
    pub fn helper_id(&self) -> Ident {
        self.helper_id.clone()
    }

    /// Returns the helper certificate fingerprint.
    pub fn fingerprint(&self) -> [u8; 32] {
        self.fingerprint
    }

    /// Opens a new code, replacing any previous one and resetting address tries.
    pub fn open(
        &self,
        permissions: Permissions,
        addresses: Vec<String>,
        now: Instant,
    ) -> Result<PairingHandle, PairingOpenError> {
        self.open_with(permissions, false, addresses, now)
    }

    /// Opens a new code that may also grant the provision permission.
    pub fn open_with(
        &self,
        mut permissions: Permissions,
        provision: bool,
        addresses: Vec<String>,
        now: Instant,
    ) -> Result<PairingHandle, PairingOpenError> {
        permissions.view = true;
        let random = getrandom::u64().map_err(|_| PairingOpenError::Random)?;
        let code = PairingCode::from_random(random);
        let offer = PairingOffer {
            helper_id: self.helper_id.clone(),
            name: self.name.clone(),
            addresses,
            fingerprint: self.fingerprint,
            code: code.clone(),
        };
        offer.to_uri().map_err(PairingOpenError::InvalidOffer)?;
        let deadline = now + PAIRING_LIFETIME;

        let mut inner = self.inner.lock().map_err(|_| PairingOpenError::Lock)?;
        if let Some(old) = inner.open.take() {
            old.sender.send_replace(PairingOutcome::Replaced);
        }
        inner.rate.reset();
        let generation = inner.next_generation;
        inner.next_generation = inner.next_generation.wrapping_add(1);
        let (sender, receiver) = watch::channel(PairingOutcome::Pending);
        inner.open = Some(OpenEntry {
            generation,
            deadline,
            code,
            permissions,
            provision,
            sender,
        });
        drop(inner);

        Ok(PairingHandle {
            offer,
            manager: self.inner.clone(),
            generation,
            deadline,
            outcome: receiver,
        })
    }

    /// Checks a phone's proof and consumes the code in one locked step.
    pub fn try_pair(
        &self,
        peer: IpAddr,
        now: Instant,
        phone_proof: &Proof,
    ) -> Result<PairingClaim, PairFailure> {
        let mut inner = self.inner.lock().map_err(|_| PairFailure::PairingClosed)?;
        let Some(open) = inner.open.as_ref() else {
            return Err(PairFailure::PairingClosed);
        };
        if now >= open.deadline {
            let open = inner.open.take();
            if let Some(open) = open {
                open.sender.send_replace(PairingOutcome::Expired);
            }
            return Err(PairFailure::PairingClosed);
        }

        // 60 random bits against at most a few thousand tries in two minutes is not searchable.
        let key = PeerKey::from_ip(peer);
        let known = inner.rate.failures.contains_key(&key);
        if known {
            if inner.rate.failures.get(&key).copied().unwrap_or(0) >= MAX_WRONG_TRIES {
                return Err(PairFailure::BadCode);
            }
        } else if !inner.rate.failures.is_empty()
            && inner.rate.failures.len() >= MAX_REMEMBERED_ADDRESSES
            && !inner.rate.allow_unknown_check(now)
        {
            return Err(PairFailure::BadCode);
        }

        let open = match inner.open.as_ref() {
            Some(open) => open,
            None => return Err(PairFailure::PairingClosed),
        };
        let expected = open.code.phone_proof(&self.fingerprint);
        if phone_proof.matches(&expected) {
            let helper_proof = open.code.helper_proof(&self.fingerprint);
            let permissions = open.permissions;
            let provision = open.provision;
            let Some(open) = inner.open.take() else {
                return Err(PairFailure::PairingClosed);
            };
            return Ok(PairingClaim {
                sender: open.sender,
                helper_proof,
                permissions,
                provision,
            });
        }

        if inner.rate.failures.len() < MAX_REMEMBERED_ADDRESSES {
            let count = inner.rate.failures.entry(key).or_insert(0);
            *count = count.saturating_add(1);
        }
        Err(PairFailure::BadCode)
    }
}

/// A handle to one open pairing code and its outcome.
pub struct PairingHandle {
    offer: PairingOffer,
    manager: Arc<Mutex<Inner>>,
    generation: u64,
    deadline: Instant,
    outcome: watch::Receiver<PairingOutcome>,
}

impl PairingHandle {
    /// Returns the offer to print as a QR code or typed details.
    pub fn offer(&self) -> &PairingOffer {
        &self.offer
    }

    /// Returns the time left before the code expires.
    pub fn remaining(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }

    /// Waits until the code is paired, expired, replaced or cancelled.
    pub async fn wait(&mut self) -> PairingOutcome {
        loop {
            let current = self.outcome.borrow_and_update().clone();
            if current != PairingOutcome::Pending {
                return current;
            }
            if Instant::now() >= self.deadline {
                expire_locked(&self.manager, self.generation);
                continue;
            }
            tokio::select! {
                changed = self.outcome.changed() => {
                    if changed.is_err() {
                        return PairingOutcome::Cancelled;
                    }
                }
                _ = tokio::time::sleep_until(self.deadline) => {
                    expire_locked(&self.manager, self.generation);
                }
            }
        }
    }

    /// Cancels the code if it is still open.
    pub fn cancel(&mut self) {
        cancel_locked(&self.manager, self.generation);
    }
}

impl Drop for PairingHandle {
    fn drop(&mut self) {
        cancel_locked(&self.manager, self.generation);
    }
}

fn expire_locked(inner: &Arc<Mutex<Inner>>, generation: u64) {
    if let Ok(mut inner) = inner.lock() {
        let matches = inner
            .open
            .as_ref()
            .is_some_and(|open| open.generation == generation);
        if matches && let Some(open) = inner.open.take() {
            open.sender.send_replace(PairingOutcome::Expired);
        }
    }
}

fn cancel_locked(inner: &Arc<Mutex<Inner>>, generation: u64) {
    if let Ok(mut inner) = inner.lock() {
        let matches = inner
            .open
            .as_ref()
            .is_some_and(|open| open.generation == generation);
        if matches && let Some(open) = inner.open.take() {
            open.sender.send_replace(PairingOutcome::Cancelled);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};
    use std::sync::{Arc, Barrier};
    use std::thread;

    fn manager() -> PairingManager {
        PairingManager::new(
            Ident::parse("h0123456789abcdef").unwrap(),
            "Test helper".to_string(),
            [9u8; 32],
        )
    }

    fn open(manager: &PairingManager, now: Instant) -> PairingHandle {
        manager
            .open(
                Permissions {
                    view: false,
                    media: true,
                    actions: false,
                },
                vec!["192.0.2.10:47800".to_string()],
                now,
            )
            .unwrap()
    }

    fn wrong_proof() -> Proof {
        Proof::from_bytes([0u8; 32])
    }

    #[test]
    fn open_sets_view_and_offer_round_trips() {
        let now = Instant::now();
        let manager = manager();
        let handle = open(&manager, now);
        assert!(handle.offer().code.display().len() == 14);
        let parsed = PairingOffer::parse(&handle.offer().to_uri().unwrap()).unwrap();
        assert_eq!(parsed.helper_id, handle.offer().helper_id);
        assert_eq!(parsed.addresses, handle.offer().addresses);
        assert!(handle.remaining() <= PAIRING_LIFETIME);
    }

    #[tokio::test]
    async fn pair_claim_completes_handle_outcome() {
        let now = Instant::now();
        let manager = manager();
        let mut handle = open(&manager, now);
        let proof = handle.offer().code.phone_proof(&handle.offer().fingerprint);
        let claim = manager
            .try_pair(
                IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)),
                now + Duration::from_secs(1),
                &proof,
            )
            .unwrap();
        assert!(claim.permissions.view);
        claim.complete("Test phone".to_string());
        let outcome = tokio::time::timeout(Duration::from_secs(1), handle.wait())
            .await
            .unwrap();
        assert_eq!(
            outcome,
            PairingOutcome::Paired {
                name: "Test phone".to_string(),
                permissions: Permissions {
                    view: true,
                    media: true,
                    actions: false
                },
                provision: false,
            }
        );
    }

    #[tokio::test]
    async fn open_another_replaces_and_resets_tries() {
        let now = Instant::now();
        let manager = manager();
        let mut first = open(&manager, now);
        let peer = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));
        for _ in 0..MAX_WRONG_TRIES {
            assert_eq!(
                manager.try_pair(peer, now, &wrong_proof()).unwrap_err(),
                PairFailure::BadCode
            );
        }
        let second = open(&manager, now + Duration::from_secs(1));
        let outcome = tokio::time::timeout(Duration::from_secs(1), first.wait())
            .await
            .unwrap();
        assert_eq!(outcome, PairingOutcome::Replaced);
        let right = second.offer().code.phone_proof(&second.offer().fingerprint);
        assert!(
            manager
                .try_pair(peer, now + Duration::from_secs(1), &right)
                .is_ok()
        );
    }

    #[tokio::test]
    async fn cancel_and_drop_cancel_code() {
        let now = Instant::now();
        let manager = manager();
        let mut handle = open(&manager, now);
        handle.cancel();
        assert_eq!(
            manager
                .try_pair(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), now, &wrong_proof())
                .unwrap_err(),
            PairFailure::PairingClosed
        );
        assert_eq!(handle.wait().await, PairingOutcome::Cancelled);

        let handle_drop = open(&manager, now);
        let right = handle_drop
            .offer()
            .code
            .phone_proof(&handle_drop.offer().fingerprint);
        drop(handle_drop);
        assert_eq!(
            manager
                .try_pair(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), now, &right)
                .unwrap_err(),
            PairFailure::PairingClosed
        );
    }

    #[tokio::test]
    async fn code_expires_after_two_minutes() {
        let now = Instant::now();
        let manager = manager();
        let mut handle = open(&manager, now);
        let right = handle.offer().code.phone_proof(&handle.offer().fingerprint);
        assert_eq!(
            manager
                .try_pair(
                    IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)),
                    now + PAIRING_LIFETIME,
                    &right
                )
                .unwrap_err(),
            PairFailure::PairingClosed
        );
        assert_eq!(handle.wait().await, PairingOutcome::Expired);
    }

    #[test]
    fn five_wrong_tries_block_one_peer_only_until_new_code() {
        let now = Instant::now();
        let manager = manager();
        let handle = open(&manager, now);
        let right = handle.offer().code.phone_proof(&handle.offer().fingerprint);
        let peer_a = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1));
        let peer_b = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));
        for _ in 0..MAX_WRONG_TRIES {
            assert_eq!(
                manager.try_pair(peer_a, now, &wrong_proof()).unwrap_err(),
                PairFailure::BadCode
            );
        }
        assert_eq!(
            manager.try_pair(peer_a, now, &right).unwrap_err(),
            PairFailure::BadCode
        );

        let new_handle = open(&manager, now + Duration::from_secs(1));
        let new_right = new_handle
            .offer()
            .code
            .phone_proof(&new_handle.offer().fingerprint);
        // A new code clears the old peer's wrong-try count.
        assert!(
            manager
                .try_pair(peer_a, now + Duration::from_secs(1), &new_right)
                .is_ok()
        );

        let handle = open(&manager, now + Duration::from_secs(2));
        let right = handle.offer().code.phone_proof(&handle.offer().fingerprint);
        for _ in 0..MAX_WRONG_TRIES {
            let _ = manager.try_pair(peer_a, now + Duration::from_secs(2), &wrong_proof());
        }
        assert!(
            manager
                .try_pair(peer_b, now + Duration::from_secs(2), &right)
                .is_ok()
        );
    }

    #[test]
    fn ipv6_peers_are_grouped_by_64_prefix() {
        let now = Instant::now();
        let manager = manager();
        let handle = open(&manager, now);
        let right = handle.offer().code.phone_proof(&handle.offer().fingerprint);
        let peer_a = IpAddr::V6("2001:db8:1:2::1".parse::<Ipv6Addr>().unwrap());
        let peer_b = IpAddr::V6("2001:db8:1:2::2".parse::<Ipv6Addr>().unwrap());
        let peer_c = IpAddr::V6("2001:db8:1:3::1".parse::<Ipv6Addr>().unwrap());
        for _ in 0..MAX_WRONG_TRIES {
            assert_eq!(
                manager.try_pair(peer_a, now, &wrong_proof()).unwrap_err(),
                PairFailure::BadCode
            );
        }
        assert_eq!(
            manager.try_pair(peer_b, now, &right).unwrap_err(),
            PairFailure::BadCode
        );
        assert!(manager.try_pair(peer_c, now, &right).is_ok());
    }

    #[test]
    fn simultaneous_right_proofs_only_one_wins() {
        let now = Instant::now();
        let manager = Arc::new(manager());
        let handle = open(&manager, now);
        let right = handle.offer().code.phone_proof(&handle.offer().fingerprint);
        let barrier = Arc::new(Barrier::new(2));
        let mut threads = Vec::new();
        for i in 0..2 {
            let manager = Arc::clone(&manager);
            let barrier = Arc::clone(&barrier);
            let proof = right.clone();
            threads.push(thread::spawn(move || {
                barrier.wait();
                manager
                    .try_pair(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 10 + i)), now, &proof)
                    .is_ok()
            }));
        }
        let wins = threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .filter(|won| *won)
            .count();
        assert_eq!(wins, 1);
    }

    #[test]
    fn full_address_memory_still_allows_bounded_unknown_tries() {
        let now = Instant::now();
        let manager = manager();
        let handle = open(&manager, now);
        let right = handle.offer().code.phone_proof(&handle.offer().fingerprint);
        for i in 0..MAX_REMEMBERED_ADDRESSES {
            let peer = IpAddr::V4(Ipv4Addr::new(192, 0, 2, i as u8));
            let _ = manager.try_pair(peer, now, &wrong_proof());
        }
        let unknown = IpAddr::V6("2001:db8::1".parse::<Ipv6Addr>().unwrap());
        for _ in 0..UNKNOWN_CHECKS_PER_SECOND {
            assert_eq!(
                manager.try_pair(unknown, now, &wrong_proof()).unwrap_err(),
                PairFailure::BadCode
            );
        }
        // Quota is used up: even the right proof is ignored without being checked.
        assert_eq!(
            manager.try_pair(unknown, now, &right).unwrap_err(),
            PairFailure::BadCode
        );
        let later = now + Duration::from_secs(1);
        assert!(manager.try_pair(unknown, later, &right).is_ok());
    }

    #[test]
    fn identity_getters_return_the_configured_values() {
        let manager = manager();
        assert_eq!(manager.helper_id().as_str(), "h0123456789abcdef");
        assert_eq!(manager.fingerprint(), [9u8; 32]);
    }

    #[tokio::test]
    async fn open_with_grants_provision_and_claim_carries_it() {
        let now = Instant::now();
        let manager = manager();
        let handle = manager
            .open_with(
                Permissions::default(),
                true,
                vec!["192.0.2.10:1".to_string()],
                now,
            )
            .unwrap();
        assert!(handle.offer().code.display().contains('-'));
        let proof = handle.offer().code.phone_proof(&handle.offer().fingerprint);
        let claim = manager
            .try_pair(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), now, &proof)
            .unwrap();
        assert!(claim.provision);
        assert!(claim.permissions.view);
        claim.abort();
        let mut handle = handle;
        assert_eq!(handle.wait().await, PairingOutcome::Cancelled);
    }

    #[test]
    fn cancelling_an_old_handle_keeps_the_new_code() {
        let now = Instant::now();
        let manager = manager();
        let mut old = open(&manager, now);
        let new = open(&manager, now);
        old.cancel();
        let proof = new.offer().code.phone_proof(&new.offer().fingerprint);
        assert!(
            manager
                .try_pair(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), now, &proof)
                .is_ok()
        );
    }
}
