use crate::{
    session::PORT,
    wire::{valid_name, DeviceId},
};
use mdns_sd::{Receiver, ServiceDaemon, ServiceEvent, ServiceInfo};
use std::{collections::BTreeMap, net::Ipv4Addr};

const PAIR_VERSION: &str = "3";
const SERVICE: &str = "_mouseanywhere._tcp.local.";

#[derive(Clone, PartialEq, Eq)]
pub struct Host {
    pub name: String,
    pub device: DeviceId,
    pub ip: Ipv4Addr,
}

pub struct Discovery {
    daemon: ServiceDaemon,
    published: Option<String>,
    events: Option<Receiver<ServiceEvent>>,
    hosts: BTreeMap<String, Host>,
}

impl Discovery {
    pub fn new(publish: Option<(&str, DeviceId)>) -> mdns_sd::Result<Self> {
        let mut service = Self {
            daemon: ServiceDaemon::new()?,
            published: None,
            events: None,
            hosts: BTreeMap::new(),
        };
        // Only announce usable IPv4 addresses. Otherwise the loopback
        // announcement can win the race and mask the LAN address.
        service
            .daemon
            .disable_interface(mdns_sd::IfKind::LoopbackV4)?;
        service.daemon.disable_interface(mdns_sd::IfKind::IPv6)?;
        if let Some((name, device)) = publish {
            let id = hex::encode(device);
            let props = [("id", id.as_str()), ("name", name), ("v", PAIR_VERSION)];
            let mut info = ServiceInfo::new(
                SERVICE,
                &id,
                &format!("ma-{id}.local."),
                "",
                PORT,
                &props[..],
            )?
            .enable_addr_auto();
            info.set_host_ttl(30)?;
            info.set_other_ttl(30)?;
            service.published = Some(info.get_fullname().to_owned());
            service.daemon.register(info)?;
        } else {
            service.events = Some(service.daemon.browse(SERVICE)?);
        }
        Ok(service)
    }

    /// Drain pending announcements and report changes to the visible host list.
    pub fn refresh(&mut self, local: DeviceId) -> bool {
        let Some(events) = &self.events else {
            return false;
        };
        Self::update_hosts(&mut self.hosts, local, events.try_iter().take(128))
    }

    fn update_hosts(
        hosts: &mut BTreeMap<String, Host>,
        local: DeviceId,
        events: impl IntoIterator<Item = ServiceEvent>,
    ) -> bool {
        let mut changed = false;
        for event in events {
            match event {
                ServiceEvent::ServiceRemoved(_, fullname) => {
                    changed |= hosts.remove(&fullname).is_some();
                }
                ServiceEvent::ServiceResolved(info) => {
                    if info.get_port() != PORT
                        || info.get_property_val_str("v") != Some(PAIR_VERSION)
                    {
                        continue;
                    }
                    let Some(device) = info
                        .get_property_val_str("id")
                        .and_then(|s| hex::decode(s).ok())
                        .and_then(|b| DeviceId::try_from(b).ok())
                    else {
                        continue;
                    };
                    let Some(name) = info.get_property_val_str("name").filter(|n| valid_name(n))
                    else {
                        continue;
                    };
                    if device == local {
                        continue;
                    }
                    let Some(ip) = info
                        .get_addresses_v4()
                        .into_iter()
                        .filter(|ip| {
                            !ip.is_loopback()
                                && !ip.is_unspecified()
                                && !ip.is_multicast()
                                && !ip.is_broadcast()
                        })
                        .min_by_key(|ip| (!ip.is_private(), *ip))
                    else {
                        continue;
                    };
                    let fullname = info.get_fullname().to_owned();
                    if hosts.len() < 64 || hosts.contains_key(&fullname) {
                        let host = Host {
                            name: name.into(),
                            device,
                            ip,
                        };
                        if hosts.get(&fullname) != Some(&host) {
                            hosts.insert(fullname, host);
                            changed = true;
                        }
                    }
                }
                _ => {}
            }
        }
        changed
    }

    pub fn hosts(&self) -> impl Iterator<Item = &Host> {
        self.hosts.values()
    }
}

impl Drop for Discovery {
    fn drop(&mut self) {
        if let Some(fullname) = &self.published {
            let _ = self.daemon.unregister(fullname);
        }
        let _ = self.daemon.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn notify_only_when_the_host_list_changes() {
        let mut hosts = BTreeMap::new();
        let id = hex::encode([1; 16]);
        let resolved = |ip: &str| {
            let props = [("id", id.as_str()), ("name", "Host"), ("v", PAIR_VERSION)];
            let info = ServiceInfo::new(SERVICE, &id, "host.local.", ip, PORT, &props[..]).unwrap();
            ServiceEvent::ServiceResolved(Box::new(info.as_resolved_service()))
        };
        let update =
            |hosts: &mut BTreeMap<_, _>, event| Discovery::update_hosts(hosts, [0; 16], [event]);
        assert!(update(&mut hosts, resolved("192.0.2.1")));
        assert!(!update(&mut hosts, resolved("192.0.2.1")));
        assert!(update(&mut hosts, resolved("192.0.2.2")));
        let fullname = hosts.keys().next().unwrap().clone();
        let removed = || ServiceEvent::ServiceRemoved(SERVICE.into(), fullname.clone());
        assert!(update(&mut hosts, removed()));
        assert!(!update(&mut hosts, removed()));
        assert!(hosts.is_empty());
    }

    #[test]
    #[ignore = "requires multicast on a LAN interface"]
    fn advertise_find_and_withdraw() {
        let id = rand::random();
        let mut browser = Discovery::new(None).unwrap();
        let host = Discovery::new(Some(("演示主机", id))).unwrap();
        let mut wait_for = |expected| {
            let start = Instant::now();
            loop {
                browser.refresh([0; 16]);
                if browser
                    .hosts()
                    .any(|h| h.device == id && h.name == "演示主机")
                    == expected
                {
                    break;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(10),
                    "expected presence: {expected}"
                );
                std::thread::sleep(Duration::from_millis(100));
            }
        };
        wait_for(true);
        drop(host);
        wait_for(false);
    }
}
