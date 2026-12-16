//! Shared helper backend: TLS WebSocket server, pairing, state and modules.

pub mod discovery;
pub mod module;
pub mod pairing;
pub mod server;
pub mod state;

#[cfg(feature = "modules-linux")]
pub mod modules;

pub use module::{ActionFuture, ActionPermission, BoxFuture, Module, ModuleContext, ModuleInfo};
pub use pairing::{PairingHandle, PairingOutcome};
pub use server::{
    Helper, HelperConfig, HelperError, HelperHandle, HelperStatus, ModuleStatus, OpenPairingError,
    TopicStatus,
};
pub use state::{HelperIdentity, MAX_PHONES, StateError, Store, StoredPhone};
