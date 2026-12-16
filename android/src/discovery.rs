//! mDNS helper discovery (`_glance._tcp.local.`) for changed helper addresses.
//!
//! Helpers publish their id and display name as TXT records on the Glance
//! service type. A resolved service gives the current addresses and port, so a
//! paired helper can be reached again after its IP address changes.

use std::collections::HashSet;
use std::net::IpAddr;

use glance_protocol::Ident;
use mdns_sd::{ResolvedService, ScopedIp, ServiceDaemon, ServiceEvent};
use tokio::sync::mpsc;

/// Service type helpers announce and phones browse.
pub const SERVICE_TYPE: &str = "_glance._tcp.local.";
/// Maximum addresses kept from one announcement.
pub const MAX_ADDRESSES: usize = 8;

/// One resolved helper announcement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredHelper {
    /// Helper id.
    pub id: String,
    /// Display name from TXT or the instance name.
    pub name: String,
    /// Current addresses, newest resolution first.
    pub addresses: Vec<String>,
}

/// Event sent from the discovery task to the helper manager.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiscoveryEvent {
    /// A helper was found or its addresses changed.
    Resolved(DiscoveredHelper),
    /// A helper's announcement disappeared.
    Removed { id: String },
}

/// Converts resolved addresses and a port into Glance addresses, IPv4 first.
pub fn service_addresses<'a>(
    addresses: impl IntoIterator<Item = &'a ScopedIp>,
    port: u16,
) -> Vec<String> {
    format_addresses(
        addresses.into_iter().map(|scoped| scoped.to_ip_addr()),
        port,
    )
}

/// Converts IP addresses and a port into sorted, deduplicated Glance addresses.
pub fn format_addresses(addresses: impl IntoIterator<Item = IpAddr>, port: u16) -> Vec<String> {
    if port == 0 {
        return Vec::new();
    }
    let mut v4 = Vec::new();
    let mut v6 = Vec::new();
    for ip in addresses {
        if ip.is_unspecified() || ip.is_multicast() {
            continue;
        }
        match ip {
            IpAddr::V4(addr) => v4.push(format!("{addr}:{port}")),
            IpAddr::V6(addr) => v6.push(format!("[{addr}]:{port}")),
        }
    }
    v4.sort();
    v4.dedup();
    v6.sort();
    v6.dedup();
    let mut out = v4;
    out.extend(v6);
    out.truncate(MAX_ADDRESSES);
    out
}

/// Extracts a discovered helper from one resolved mDNS service.
pub fn from_resolved(resolved: &ResolvedService) -> Option<DiscoveredHelper> {
    let raw_id = resolved
        .txt_properties
        .get_property_val_str("id")
        .map(str::to_owned)
        .or_else(|| Some(mdns_sd::instance_name_unescaped(&resolved.fullname)))?;
    let id = Ident::parse(&raw_id).ok()?.as_str().to_owned();
    let name = resolved
        .txt_properties
        .get_property_val_str("name")
        .filter(|name| !name.trim().is_empty())
        .map(|name| name.chars().take(64).collect::<String>())
        .unwrap_or_else(|| mdns_sd::instance_name_unescaped(&resolved.fullname));
    let addresses = service_addresses(resolved.addresses.iter(), resolved.port);
    if addresses.is_empty() {
        return None;
    }
    Some(DiscoveredHelper {
        id,
        name,
        addresses,
    })
}

/// Runs browsing until the task is aborted or the daemon stops.
pub async fn browse(events: mpsc::UnboundedSender<DiscoveryEvent>) {
    let daemon = match ServiceDaemon::new() {
        Ok(daemon) => daemon,
        Err(_) => return,
    };
    let receiver = match daemon.browse(SERVICE_TYPE) {
        Ok(receiver) => receiver,
        Err(_) => {
            let _ = daemon.shutdown();
            return;
        }
    };
    let mut seen = HashSet::new();
    while let Ok(event) = receiver.recv_async().await {
        match event {
            ServiceEvent::ServiceResolved(resolved) => {
                if let Some(helper) = from_resolved(&resolved)
                    && seen.insert((helper.id.clone(), helper.addresses.clone()))
                {
                    let _ = events.send(DiscoveryEvent::Resolved(helper));
                }
            }
            ServiceEvent::ServiceRemoved(_service_type, fullname) => {
                let instance = mdns_sd::instance_name_unescaped(&fullname);
                if let Ok(id) = Ident::parse(&instance) {
                    let _ = events.send(DiscoveryEvent::Removed {
                        id: id.as_str().to_owned(),
                    });
                }
            }
            _ => {}
        }
    }
    let _ = daemon.shutdown();
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[test]
    fn addresses_are_formatted_sorted_and_bounded() {
        let addresses = format_addresses(
            [
                IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1)),
                IpAddr::V4(Ipv4Addr::new(192, 0, 2, 20)),
                IpAddr::V4(Ipv4Addr::new(192, 0, 2, 10)),
                IpAddr::V4(Ipv4Addr::new(192, 0, 2, 10)),
                IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            ],
            47800,
        );
        assert_eq!(
            addresses,
            vec![
                "192.0.2.10:47800".to_owned(),
                "192.0.2.20:47800".to_owned(),
                "[2001:db8::1]:47800".to_owned(),
            ]
        );
        assert!(format_addresses([IpAddr::V4(Ipv4Addr::LOCALHOST)], 0).is_empty());
    }

    #[test]
    fn addresses_are_capped_and_multicast_is_ignored() {
        let mut expected: Vec<String> = (1..=12).map(|last| format!("192.0.2.{last}:80")).collect();
        expected.sort();
        expected.truncate(MAX_ADDRESSES);
        let addresses = format_addresses(
            (1..=12).map(|last| IpAddr::V4(Ipv4Addr::new(192, 0, 2, last))),
            80,
        );
        assert_eq!(addresses, expected);

        let multicast = [
            IpAddr::V4(Ipv4Addr::new(224, 0, 0, 1)),
            IpAddr::V6(Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 1)),
        ];
        assert!(format_addresses(multicast, 80).is_empty());
    }

    #[test]
    fn scoped_addresses_use_the_service_port() {
        let scoped = [
            ScopedIp::from(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 5))),
            ScopedIp::from(IpAddr::V6(Ipv6Addr::LOCALHOST)),
        ];
        assert_eq!(
            service_addresses(scoped.iter(), 1234),
            vec!["192.0.2.5:1234".to_owned(), "[::1]:1234".to_owned()]
        );
    }

    #[test]
    fn helper_id_validation_rejects_bad_instance_names() {
        assert!(Ident::parse("Upper").is_err());
        assert!(Ident::parse("h0123456789abcdef").is_ok());
        assert_eq!(SERVICE_TYPE, "_glance._tcp.local.");
    }
}
