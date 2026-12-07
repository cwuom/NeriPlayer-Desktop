//! Windows / Linux：用 mdns-sd 自己收发 mDNS

use std::collections::BTreeMap;

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use parking_lot::Mutex;

use super::{Found, SERVICE_TYPE};

const TXT_KEYS: [&str; 3] = ["room", "name", "version"];

fn full_type() -> String {
    format!("{SERVICE_TYPE}.local.")
}

pub(super) struct Backend {
    daemon: ServiceDaemon,
    registered: Mutex<Option<String>>,
    browsing: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Backend {
    pub(super) fn new() -> Result<Self, String> {
        let daemon = ServiceDaemon::new().map_err(|error| error.to_string())?;
        // 只广播 IPv4：链路本地 IPv6 要带接口 scope 才连得上，混进广播只会让成员挑到连不上的地址
        daemon
            .disable_interface(mdns_sd::IfKind::IPv6)
            .map_err(|error| error.to_string())?;
        Ok(Self {
            daemon,
            registered: Mutex::new(None),
            browsing: Mutex::new(None),
        })
    }

    pub(super) fn advertise(
        &self,
        instance: &str,
        port: u16,
        properties: &[(&str, String)],
    ) -> Result<(), String> {
        self.unregister();
        let host = format!("{}.local.", instance.to_ascii_lowercase());
        let info = ServiceInfo::new(&full_type(), instance, &host, "", port, properties)
            .map_err(|error| error.to_string())?
            .enable_addr_auto();
        let fullname = info.get_fullname().to_string();
        self.daemon
            .register(info)
            .map_err(|error| error.to_string())?;
        *self.registered.lock() = Some(fullname);
        Ok(())
    }

    pub(super) fn unregister(&self) {
        if let Some(fullname) = self.registered.lock().take() {
            let _ = self.daemon.unregister(&fullname);
        }
    }

    pub(super) fn browse(
        &self,
        mut on_found: impl FnMut(Found) + Send + 'static,
    ) -> Result<(), String> {
        let mut browsing = self.browsing.lock();
        if browsing.is_some() {
            return Ok(());
        }
        let receiver = self
            .daemon
            .browse(&full_type())
            .map_err(|error| error.to_string())?;
        *browsing = Some(std::thread::spawn(move || {
            while let Ok(event) = receiver.recv() {
                let found = match event {
                    ServiceEvent::ServiceResolved(service) => {
                        let txt: BTreeMap<String, String> = TXT_KEYS
                            .iter()
                            .filter_map(|key| {
                                let value = service.get_property_val_str(key)?;
                                Some((key.to_string(), value.to_string()))
                            })
                            .collect();
                        Found::Resolved {
                            key: service.get_fullname().to_string(),
                            port: service.get_port(),
                            txt,
                            addresses: service
                                .get_addresses()
                                .iter()
                                .map(|ip| ip.to_ip_addr())
                                .collect(),
                        }
                    }
                    ServiceEvent::ServiceRemoved(_, fullname) => Found::Removed(fullname),
                    ServiceEvent::SearchStopped(_) => break,
                    _ => continue,
                };
                on_found(found);
            }
        }));
        Ok(())
    }

    pub(super) fn stop_browse(&self) {
        if self.browsing.lock().take().is_some() {
            let _ = self.daemon.stop_browse(&full_type());
        }
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        self.unregister();
        self.stop_browse();
        let _ = self.daemon.shutdown();
    }
}
