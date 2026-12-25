//! Finds other Runami servers on the network with mDNS, and lets them find this one.
//! Works next to avahi-daemon: both listen on the shared multicast port.

use std::sync::Arc;
use std::time::Duration;

use mdns_sd::{IfKind, ServiceDaemon, ServiceEvent, ServiceInfo};
use tracing::{info, warn};

use crate::api::API_VERSION;
use crate::peers::Peers;

const SERVICE_TYPE: &str = "_runami._tcp.local.";
/// DNS labels, such as the instance name, hold at most 63 bytes.
const MAX_LABEL_BYTES: usize = 63;

pub struct Discovery {
    daemon: ServiceDaemon,
}

impl Discovery {
    /// Runami works without discovery, so a failure is only logged.
    pub fn start(id: &str, name: &str, port: u16, peers: Arc<Peers>) -> Option<Self> {
        match Self::try_start(id, name, port, peers) {
            Ok(discovery) => {
                info!("Discoverable as '{}'", name);
                Some(discovery)
            }
            Err(e) => {
                warn!("Discovery is off, add devices by address instead: {}", e);
                None
            }
        }
    }

    fn try_start(id: &str, name: &str, port: u16, peers: Arc<Peers>) -> mdns_sd::Result<Self> {
        let daemon = ServiceDaemon::new()?;
        // The server only listens on IPv4, and loopback is no use to other devices.
        daemon.disable_interface(vec![IfKind::IPv6, IfKind::LoopbackV4])?;

        // The PC's own "name.local" belongs to avahi, so this uses a separate host name.
        let host = format!("runami-{}.local.", id.split('-').next().unwrap_or(id));
        let version = API_VERSION.to_string();
        let txt = [("id", id), ("api", version.as_str())];
        let service =
            ServiceInfo::new(SERVICE_TYPE, instance_name(name), &host, "", port, &txt[..])?
                .enable_addr_auto();
        daemon.register(service)?;

        let events = daemon.browse(SERVICE_TYPE)?;
        tokio::spawn(async move {
            while let Ok(event) = events.recv_async().await {
                match event {
                    ServiceEvent::ServiceResolved(service) => {
                        let Some(id) = service.get_property_val_str("id") else {
                            continue;
                        };
                        let addresses = service.get_addresses_v4().into_iter();
                        peers.found(&service.fullname, id, addresses, service.port);
                    }
                    ServiceEvent::ServiceRemoved(_, fullname) => peers.lost(&fullname),
                    _ => {}
                }
            }
        });

        Ok(Self { daemon })
    }

    /// Tells the network that this server is gone.
    pub async fn stop(self) {
        if let Ok(done) = self.daemon.shutdown() {
            let _ = tokio::time::timeout(Duration::from_secs(1), done.recv_async()).await;
        }
    }
}

/// Shortens a name to what fits in a DNS label.
fn instance_name(name: &str) -> &str {
    &name[..name.floor_char_boundary(MAX_LABEL_BYTES)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_names_are_cut_between_characters() {
        assert_eq!(instance_name("Pixel 8"), "Pixel 8");
        assert_eq!(instance_name(&"é".repeat(40)), "é".repeat(31));
    }
}
