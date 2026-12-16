//! Finding other devices on the local network with mDNS (DNS-SD).
//!
//! Each running app advertises `_mpsync._tcp.local.` with its id, name,
//! platform, public key and whether it is waiting to be paired. Nothing in
//! the advertisement is trusted: the key exchange proves who a device is.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use serde::Serialize;
use tokio::sync::broadcast;

use crate::SyncEvent;
use crate::identity::{Identity, Platform, b64, unb64};

pub const SERVICE_TYPE: &str = "_mpsync._tcp.local.";

/// Another device seen on the network.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiscoveredDevice {
    pub id: String,
    pub name: String,
    pub platform: Platform,
    #[serde(skip)]
    pub public_key: Vec<u8>,
    pub addrs: Vec<SocketAddr>,
    /// It is showing a pairing code right now.
    pub pairing_open: bool,
}

pub(crate) struct Discovery {
    daemon: ServiceDaemon,
    id: String,
    name: String,
    platform: Platform,
    public_key: String,
    port: u16,
    found: Arc<Mutex<HashMap<String, DiscoveredDevice>>>,
}

impl Discovery {
    pub fn start(
        me: &Identity,
        port: u16,
        events: broadcast::Sender<SyncEvent>,
    ) -> Result<Self, mdns_sd::Error> {
        let daemon = ServiceDaemon::new()?;
        let d = Self {
            daemon,
            id: me.id(),
            name: me.name.clone(),
            platform: me.platform,
            public_key: b64(me.public_key()),
            port,
            found: Arc::default(),
        };
        d.advertise(false)?;

        let rx = d.daemon.browse(SERVICE_TYPE)?;
        let found = d.found.clone();
        let my_id = d.id.clone();
        std::thread::Builder::new()
            .name("mp-pairing-mdns".into())
            .spawn(move || {
                // Fullname to id, to handle removals.
                let mut names: HashMap<String, String> = HashMap::new();
                while let Ok(ev) = rx.recv() {
                    let changed = match ev {
                        ServiceEvent::ServiceResolved(svc) => {
                            let get = |k: &str| svc.get_property_val_str(k).map(str::to_owned);
                            let (Some(id), Some(pk)) =
                                (get("id"), get("pk").as_deref().and_then(unb64))
                            else {
                                continue;
                            };
                            if id == my_id || pk.len() != 32 {
                                continue;
                            }
                            let mut addrs: Vec<SocketAddr> = svc
                                .get_addresses()
                                .iter()
                                .map(|a| a.to_ip_addr())
                                .filter(usable)
                                .map(|ip| SocketAddr::new(ip, svc.get_port()))
                                .collect();
                            addrs.sort_by_key(|a| (a.is_ipv6(), *a));
                            let dev = DiscoveredDevice {
                                id: id.clone(),
                                name: get("n").unwrap_or_else(|| id.clone()),
                                platform: match get("p").as_deref() {
                                    Some("windows") => Platform::Windows,
                                    Some("androidtv") => Platform::AndroidTv,
                                    _ => Platform::Other,
                                },
                                public_key: pk,
                                addrs,
                                pairing_open: get("pair").as_deref() == Some("1"),
                            };
                            names.insert(svc.get_fullname().to_owned(), id.clone());
                            let mut f = found.lock().unwrap_or_else(|e| e.into_inner());
                            f.insert(id, dev.clone()) != Some(dev)
                        }
                        ServiceEvent::ServiceRemoved(_, fullname) => {
                            names.remove(&fullname).is_some_and(|id| {
                                found
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .remove(&id)
                                    .is_some()
                            })
                        }
                        ServiceEvent::SearchStopped(_) => break,
                        _ => false,
                    };
                    if changed {
                        let _ = events.send(SyncEvent::DevicesChanged);
                    }
                }
            })
            .map_err(|e| mdns_sd::Error::Msg(e.to_string()))?;
        Ok(d)
    }

    /// (Re-)register our service; `pairing` sets the "waiting" flag.
    pub fn advertise(&self, pairing: bool) -> Result<(), mdns_sd::Error> {
        let platform = match self.platform {
            Platform::Windows => "windows",
            Platform::AndroidTv => "androidtv",
            Platform::Other => "other",
        };
        let props = [
            ("v", "1"),
            ("id", self.id.as_str()),
            ("n", self.name.as_str()),
            ("p", platform),
            ("pk", self.public_key.as_str()),
            ("pair", if pairing { "1" } else { "0" }),
        ];
        let info = ServiceInfo::new(
            SERVICE_TYPE,
            &self.id,
            &format!("mp-{}.local.", self.id),
            "",
            self.port,
            &props[..],
        )?
        .enable_addr_auto();
        self.daemon.register(info)
    }

    pub fn devices(&self) -> Vec<DiscoveredDevice> {
        let mut v: Vec<_> = self
            .found
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect();
        v.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        v
    }

    pub fn get(&self, id: &str) -> Option<DiscoveredDevice> {
        self.found
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .cloned()
    }

    pub fn stop(&self) {
        let _ = self.daemon.stop_browse(SERVICE_TYPE);
        let _ = self.daemon.shutdown();
    }
}

fn usable(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => !v4.is_loopback() && !v4.is_unspecified() && !v4.is_link_local(),
        // Link-local v6 needs a scope id we don't carry; skip it.
        IpAddr::V6(v6) => {
            !v6.is_loopback() && !v6.is_unspecified() && (v6.segments()[0] & 0xffc0) != 0xfe80
        }
    }
}

/// This machine's LAN addresses (IPv4 first), for the QR code.
pub fn local_addrs(port: u16) -> Vec<SocketAddr> {
    let mut out: Vec<SocketAddr> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| !i.is_loopback())
        .map(|i| i.ip())
        .filter(usable)
        .map(|ip| SocketAddr::new(ip, port))
        .collect();
    out.sort_by_key(|a| (a.is_ipv6(), *a));
    out.dedup();
    out.truncate(4);
    out
}
