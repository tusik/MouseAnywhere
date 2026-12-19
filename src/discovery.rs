use crate::{
    session::PORT,
    wire::{valid_name, DeviceId},
};
use mdns_sd::{Receiver, ServiceDaemon, ServiceEvent, ServiceInfo};
use std::{collections::BTreeMap, net::Ipv4Addr};

const PAIR_VERSION: &str = "3";
const SERVICE: &str = "_mouseanywhere._tcp.local.";

#[derive(Clone)]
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

    pub fn refresh(&mut self, local: DeviceId) {
        let Some(events) = &self.events else { return };
        for event in events.try_iter().take(128) {
            match event {
                ServiceEvent::ServiceRemoved(_, fullname) => {
                    self.hosts.remove(&fullname);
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
                    if self.hosts.len() < 64 || self.hosts.contains_key(&fullname) {
                        self.hosts.insert(
                            fullname,
                            Host {
                                name: name.into(),
                                device,
                                ip,
                            },
                        );
                    }
                }
                _ => {}
            }
        }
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
