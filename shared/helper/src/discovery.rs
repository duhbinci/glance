//! mDNS announcement of a running helper on the local network.
//!
//! The phone browses `_glance._tcp.local.` and reads the helper id from TXT.
//! The pinned certificate fingerprint is still checked when connecting, so an
//! address change only helps the phone find the same helper again.

use mdns_sd::{ServiceDaemon, ServiceInfo};

/// Service type helpers announce and phones browse.
pub const SERVICE_TYPE: &str = "_glance._tcp.local.";

/// Keeps one helper announcement alive until shutdown.
pub struct Announcement {
    daemon: ServiceDaemon,
    fullname: String,
}

impl Announcement {
    /// Starts announcing one helper on all usable interfaces.
    pub fn start(helper_id: &str, name: &str, port: u16) -> Result<Self, mdns_sd::Error> {
        if port == 0 {
            return Err(mdns_sd::Error::Msg("helper port is zero".to_owned()));
        }
        let daemon = ServiceDaemon::new()?;
        let hostname = format!("glance-{helper_id}.local.");
        let properties = [("id", helper_id), ("name", name)];
        let info = ServiceInfo::new(
            SERVICE_TYPE,
            helper_id,
            &hostname,
            (),
            port,
            properties.as_slice(),
        )?
        .enable_addr_auto();
        let fullname = info.get_fullname().to_owned();
        daemon.register(info)?;
        Ok(Self { daemon, fullname })
    }

    /// Stops announcing and shuts down the mDNS daemon.
    pub fn shutdown(self) {
        let _ = self.daemon.unregister(&self.fullname);
        let _ = self.daemon.shutdown();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn zero_port_is_rejected_before_starting_daemon() {
        assert!(Announcement::start("h0123456789abcdef", "Test helper", 0).is_err());
        assert_eq!(SERVICE_TYPE, "_glance._tcp.local.");
    }
}
