//! In-process provisioning API for the window's "Send a calendar" page.
//!
//! The tray UI runs in the same process as the helper and calls these functions with the
//! running [`HelperHandle`]. Values travel to the phone only over the helper's pinned TLS
//! connection, only to phones paired with the provision permission, and the phone asks the
//! user before storing. Values are never logged.

// The tray UI is the caller; until it lands these are only used by tests.
#![allow(dead_code)]

use glance_helper_core::{
    HelperHandle, ProvisionError, ProvisionOutcome, ProvisionRequest, StateError,
};
use glance_protocol::{Ident, Permissions, ProvisionKind, SecretText};
use zeroize::Zeroizing;

/// A paired phone as shown on the Send a calendar page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceInfo {
    /// Phone id.
    pub id: Ident,
    /// Phone name.
    pub name: String,
    /// Permissions granted at pairing.
    pub permissions: Permissions,
    /// May receive provisioned secrets.
    pub provision: bool,
    /// Has a signed-in connection right now.
    pub connected: bool,
}

/// Lists paired phones with their grants and whether they are connected.
pub fn list_devices(helper: &HelperHandle) -> Result<Vec<DeviceInfo>, StateError> {
    Ok(helper
        .devices()?
        .into_iter()
        .map(|phone| DeviceInfo {
            connected: helper.is_connected(&phone.id),
            id: phone.id,
            name: phone.name,
            permissions: phone.permissions,
            provision: phone.provision,
        })
        .collect())
}

/// Builds a request, moving the value out of the caller's zeroizing buffer.
pub fn build_request(
    kind: ProvisionKind,
    name: Option<String>,
    mut value: Zeroizing<String>,
    replace: bool,
) -> ProvisionRequest {
    let text = std::mem::take(&mut *value);
    ProvisionRequest {
        item: kind,
        name,
        value: SecretText::new(text),
        replace,
    }
}

/// Sends a secret to one phone, or to every paired phone when `device` is None, and waits
/// for each phone's answer (up to `PROVISION_TIMEOUT`, as the user confirms on the phone).
pub async fn send_provision(
    helper: &HelperHandle,
    kind: ProvisionKind,
    name: Option<String>,
    value: Zeroizing<String>,
    replace: bool,
    device: Option<&Ident>,
) -> Result<Vec<ProvisionOutcome>, ProvisionError> {
    helper
        .provision(build_request(kind, name, value, replace), device)
        .await
}

/// Convenience for a calendar ICS subscription URL (treated as a secret).
pub async fn send_calendar_url(
    helper: &HelperHandle,
    url: Zeroizing<String>,
    device: Option<&Ident>,
) -> Result<Vec<ProvisionOutcome>, ProvisionError> {
    send_provision(
        helper,
        ProvisionKind::CalendarIcsUrl,
        None,
        url,
        true,
        device,
    )
    .await
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn request_takes_value_without_copying_into_debug() {
        let request = build_request(
            ProvisionKind::GithubToken,
            Some("Work".to_string()),
            Zeroizing::new("ghp_secret".to_string()),
            true,
        );
        assert_eq!(request.value.expose(), "ghp_secret");
        assert!(!format!("{request:?}").contains("ghp_secret"));
    }

    #[test]
    fn request_keeps_kind_name_and_replace() {
        let request = build_request(
            ProvisionKind::CalendarIcsUrl,
            None,
            Zeroizing::new(String::new()),
            false,
        );
        assert_eq!(request.item, ProvisionKind::CalendarIcsUrl);
        assert_eq!(request.name, None);
        assert!(!request.replace);
        assert_eq!(request.value.expose(), "");
    }

    #[tokio::test]
    async fn a_fresh_helper_lists_no_devices() {
        use glance_helper_core::{Helper, HelperConfig};
        use std::net::{Ipv4Addr, SocketAddr};

        let dir = std::env::temp_dir().join(format!("glance-provision-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let helper = Helper::start(
            HelperConfig::new(
                dir.clone(),
                "Test PC",
                vec![SocketAddr::from((Ipv4Addr::LOCALHOST, 0))],
            ),
            Vec::new(),
        )
        .await
        .unwrap();
        assert!(list_devices(&helper).unwrap().is_empty());
        helper.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
