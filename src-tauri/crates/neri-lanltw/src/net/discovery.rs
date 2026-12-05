//! 房间广播与发现：与 Android NSD 使用同一个 DNS-SD 服务类型和 TXT 字段（room、name、version），
//! 两端可以互相发现。只展示协议版本一致的房间

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::Arc;

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use parking_lot::Mutex;
use serde::Serialize;

const SERVICE_TYPE: &str = "_neriplayer._tcp.local.";
const MAX_ROOM_ID_CHARS: usize = 64;
const MAX_NAME_CHARS: usize = 24;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DiscoveredRoom {
    pub key: String,
    pub name: String,
    pub address: String,
    pub port: u16,
}

pub struct LanDiscovery {
    daemon: ServiceDaemon,
    registered: Mutex<Option<String>>,
    browsing: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl LanDiscovery {
    pub fn new() -> Result<Self, String> {
        let daemon = ServiceDaemon::new().map_err(|error| error.to_string())?;
        // 房间服务只监听 IPv4，广播里不能出现连不上的 IPv6 地址
        daemon
            .disable_interface(mdns_sd::IfKind::IPv6)
            .map_err(|error| error.to_string())?;
        Ok(Self {
            daemon,
            registered: Mutex::new(None),
            browsing: Mutex::new(None),
        })
    }

    /// 主控广播房间；端口是 WebSocket 服务端口，主控令牌不进入广播
    pub fn advertise(
        &self,
        room_id: &str,
        name: &str,
        port: u16,
        version: u32,
    ) -> Result<(), String> {
        self.unregister();
        let short: String = room_id
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(8)
            .collect();
        let instance = format!("Neri-{short}");
        let host = format!("neri-{short}.local.");
        let properties = [
            ("room", room_id.to_string()),
            (
                "name",
                name.chars().take(MAX_NAME_CHARS).collect::<String>(),
            ),
            ("version", version.to_string()),
        ];
        let info = ServiceInfo::new(SERVICE_TYPE, &instance, &host, "", port, &properties[..])
            .map_err(|error| error.to_string())?
            .enable_addr_auto();
        let fullname = info.get_fullname().to_string();
        self.daemon
            .register(info)
            .map_err(|error| error.to_string())?;
        *self.registered.lock() = Some(fullname);
        Ok(())
    }

    pub fn unregister(&self) {
        if let Some(fullname) = self.registered.lock().take() {
            let _ = self.daemon.unregister(&fullname);
        }
    }

    /// 持续浏览，房间列表每次变化都整体回调；重复调用不会开第二个浏览
    pub fn browse(
        &self,
        version: u32,
        on_change: impl Fn(Vec<DiscoveredRoom>) + Send + 'static,
    ) -> Result<(), String> {
        let mut browsing = self.browsing.lock();
        if browsing.is_some() {
            return Ok(());
        }
        let receiver = self
            .daemon
            .browse(SERVICE_TYPE)
            .map_err(|error| error.to_string())?;
        let rooms: Arc<Mutex<BTreeMap<String, DiscoveredRoom>>> = Arc::default();
        let expected = version.to_string();
        *browsing = Some(std::thread::spawn(move || {
            while let Ok(event) = receiver.recv() {
                let changed = match event {
                    ServiceEvent::ServiceResolved(service) => {
                        let room = service.get_property_val_str("room").map(str::to_string);
                        let version = service.get_property_val_str("version");
                        let address = preferred_address(
                            service.get_addresses().iter().map(|ip| ip.to_ip_addr()),
                        );
                        match (room, address) {
                            (Some(room), Some(address))
                                if version == Some(expected.as_str())
                                    && room.chars().count() <= MAX_ROOM_ID_CHARS =>
                            {
                                let name = service
                                    .get_property_val_str("name")
                                    .map(|name| name.chars().take(MAX_NAME_CHARS).collect())
                                    .unwrap_or_else(|| service.get_fullname().to_string());
                                let entry = DiscoveredRoom {
                                    key: room,
                                    name,
                                    address,
                                    port: service.get_port(),
                                };
                                let mut rooms = rooms.lock();
                                let previous =
                                    rooms.insert(service.get_fullname().to_string(), entry.clone());
                                previous.as_ref() != Some(&entry)
                            }
                            _ => false,
                        }
                    }
                    ServiceEvent::ServiceRemoved(_, fullname) => {
                        rooms.lock().remove(&fullname).is_some()
                    }
                    ServiceEvent::SearchStopped(_) => break,
                    _ => false,
                };
                if changed {
                    let mut list: Vec<DiscoveredRoom> = Vec::new();
                    for room in rooms.lock().values() {
                        if !list.iter().any(|known| known.key == room.key) {
                            list.push(room.clone());
                        }
                    }
                    list.sort_by(|a, b| a.name.cmp(&b.name));
                    on_change(list);
                }
            }
        }));
        Ok(())
    }

    pub fn stop_browse(&self) {
        if self.browsing.lock().take().is_some() {
            let _ = self.daemon.stop_browse(SERVICE_TYPE);
        }
    }
}

impl Drop for LanDiscovery {
    fn drop(&mut self) {
        self.unregister();
        self.stop_browse();
        let _ = self.daemon.shutdown();
    }
}

/// 同一台设备常同时广播多个地址：优先局域网 IPv4，其次非链路本地的 IPv6
fn preferred_address(addresses: impl Iterator<Item = IpAddr>) -> Option<String> {
    let mut v4 = None;
    let mut v6 = None;
    for address in addresses {
        match address {
            IpAddr::V4(ip)
                if !ip.is_loopback()
                    && !ip.is_link_local()
                    && (v4.is_none() || ip.is_private()) =>
            {
                v4 = Some(ip.to_string());
            }
            IpAddr::V6(ip) if !ip.is_loopback() && (ip.segments()[0] & 0xffc0) != 0xfe80 => {
                v6.get_or_insert_with(|| ip.to_string());
            }
            _ => {}
        }
    }
    v4.or(v6)
}

#[cfg(test)]
mod tests {
    use super::preferred_address;
    use std::net::IpAddr;

    #[test]
    fn private_ipv4_is_preferred_over_other_addresses() {
        let addresses: Vec<IpAddr> = ["fe80::1", "2001:db8::2", "169.254.3.4", "10.0.0.8"]
            .iter()
            .map(|value| value.parse().unwrap())
            .collect();
        assert_eq!(
            preferred_address(addresses.into_iter()),
            Some("10.0.0.8".into())
        );
    }
}
