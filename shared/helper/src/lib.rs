//! Shared helper backend: TLS WebSocket server, pairing, state and modules.

pub mod module;
pub mod pairing;
pub mod server;
pub mod state;

#[cfg(feature = "modules-linux")]
pub mod modules;

pub use module::{
    ActionFuture, ActionPermission, BoxFuture, Module, ModuleContext, ModuleInfo,
};
pub use pairing::{PairingHandle, PairingOutcome};
pub use server::{
    Helper, HelperConfig, HelperError, HelperHandle, HelperStatus, OpenPairingError,
    ModuleStatus, TopicStatus,
};
pub use state::{HelperIdentity, StoredPhone, Store, StateError, MAX_PHONES};
