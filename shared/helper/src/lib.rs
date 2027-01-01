//! Shared helper backend: TLS WebSocket server, pairing, state and modules.

pub mod discovery;
pub mod module;
pub mod pairing;
pub mod server;
pub mod state;

#[cfg(any(feature = "modules-linux", feature = "modules-windows"))]
pub mod modules;

pub use module::{ActionFuture, ActionPermission, BoxFuture, Module, ModuleContext, ModuleInfo};
pub use pairing::{PairingHandle, PairingOutcome};
pub use server::{
    Helper, HelperConfig, HelperError, HelperHandle, HelperStatus, ModuleStatus, OpenPairingError,
    PROVISION_TIMEOUT, ProvisionError, ProvisionOutcome, ProvisionRequest, ProvisionStatus,
    TopicStatus,
};
pub use state::{HelperIdentity, MAX_PHONES, SettingsBackup, StateError, Store, StoredPhone};
