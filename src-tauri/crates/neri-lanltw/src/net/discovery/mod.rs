//! 房间广播与发现：与 Android NSD 使用同一个 DNS-SD 服务类型和 TXT 字段（room、name、version），
//! 两端可以互相发现。只展示协议版本一致的房间。
//! macOS 交给系统 mDNSResponder（本地网络隐私会拦截自建套接字收组播），其他平台用 mdns-sd

use std::collections::BTreeMap;
use std::net::IpAddr;

use serde::Serialize;

#[cfg(not(target_os = "macos"))]
mod mdns;
#[cfg(target_os = "macos")]
mod system;

#[cfg(not(target_os = "macos"))]
use mdns::Backend;
#[cfg(target_os = "macos")]
use system::Backend;

/// DNS-SD 服务类型（不含域），macOS 的 Info.plist 里 NSBonjourServices 要声明同一个
const SERVICE_TYPE: &str = "_neriplayer._tcp";
const MAX_ROOM_ID_CHARS: usize = 64;
const MAX_NAME_CHARS: usize = 24;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DiscoveredRoom {
    pub key: String,
    pub name: String,
    pub address: String,
    pub port: u16,
}

/// 后端解析出或移除的服务；`key` 在同一后端内唯一标识一个服务实例
#[derive(Debug)]
enum Found {
    Resolved {
        key: String,
        port: u16,
        txt: BTreeMap<String, String>,
        addresses: Vec<IpAddr>,
    },
    Removed(String),
}

pub struct LanDiscovery {
    backend: Backend,
}

impl LanDiscovery {
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            backend: Backend::new()?,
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
        let short: String = room_id
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(8)
            .collect();
        let properties = [
            ("room", room_id.to_string()),
            ("name", name.chars().take(MAX_NAME_CHARS).collect()),
            ("version", version.to_string()),
        ];
        self.backend
            .advertise(&format!("Neri-{short}"), port, &properties)
    }

    pub fn unregister(&self) {
        self.backend.unregister();
    }

    /// 持续浏览，房间列表每次变化都整体回调；重复调用不会开第二个浏览
    pub fn browse(
        &self,
        version: u32,
        on_change: impl Fn(Vec<DiscoveredRoom>) + Send + 'static,
    ) -> Result<(), String> {
        let mut table = RoomTable::new(version);
        self.backend.browse(move |found| {
            if table.apply(found) {
                on_change(table.list());
            }
        })
    }

    pub fn stop_browse(&self) {
        self.backend.stop_browse();
    }
}

/// 按服务实例记录可加入的房间；同一房间从多个实例出现时只展示一个
struct RoomTable {
    expected_version: String,
    rooms: BTreeMap<String, DiscoveredRoom>,
}

impl RoomTable {
    fn new(version: u32) -> Self {
        Self {
            expected_version: version.to_string(),
            rooms: BTreeMap::new(),
        }
    }

    /// 返回房间列表是否变化
    fn apply(&mut self, found: Found) -> bool {
        match found {
            Found::Resolved {
                key,
                port,
                txt,
                addresses,
            } => {
                let Some(room) = self.room_from(&key, port, &txt, addresses.clone()) else {
                    log::debug!("lan discovery ignored {key}: txt {txt:?} addresses {addresses:?}");
                    return false;
                };
                let previous = self.rooms.insert(key, room.clone());
                previous.as_ref() != Some(&room)
            }
            Found::Removed(key) => self.rooms.remove(&key).is_some(),
        }
    }

    fn room_from(
        &self,
        key: &str,
        port: u16,
        txt: &BTreeMap<String, String>,
        addresses: Vec<IpAddr>,
    ) -> Option<DiscoveredRoom> {
        let room = txt.get("room")?;
        if txt.get("version") != Some(&self.expected_version)
            || room.chars().count() > MAX_ROOM_ID_CHARS
        {
            return None;
        }
        let name = txt
            .get("name")
            .map(|name| name.chars().take(MAX_NAME_CHARS).collect())
            .unwrap_or_else(|| key.to_string());
        Some(DiscoveredRoom {
            key: room.clone(),
            name,
            address: preferred_address(addresses.into_iter())?,
            port,
        })
    }

    fn list(&self) -> Vec<DiscoveredRoom> {
        let mut list: Vec<DiscoveredRoom> = Vec::new();
        for room in self.rooms.values() {
            if !list.iter().any(|known| known.key == room.key) {
                list.push(room.clone());
            }
        }
        list.sort_by(|a, b| a.name.cmp(&b.name));
        list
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
    use super::{preferred_address, Found, RoomTable};
    use std::collections::BTreeMap;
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

    fn resolved(key: &str, room: &str, name: Option<&str>, version: &str, ip: &str) -> Found {
        let mut txt = BTreeMap::from([
            ("room".to_string(), room.to_string()),
            ("version".to_string(), version.to_string()),
        ]);
        if let Some(name) = name {
            txt.insert("name".into(), name.into());
        }
        Found::Resolved {
            key: key.into(),
            port: 40749,
            txt,
            addresses: vec![ip.parse().unwrap()],
        }
    }

    #[test]
    fn lists_matching_rooms_once_by_room_id_sorted_by_name() {
        let mut table = RoomTable::new(9);
        assert!(table.apply(resolved(
            "Neri-b",
            "room-b",
            Some("Phone"),
            "9",
            "192.168.0.230"
        )));
        assert!(!table.apply(resolved(
            "Neri-b",
            "room-b",
            Some("Phone"),
            "9",
            "192.168.0.230"
        )));
        assert!(table.apply(resolved("Neri-a", "room-a", None, "9", "192.168.0.231")));
        assert!(table.apply(resolved(
            "Neri-b (2)",
            "room-b",
            Some("Phone"),
            "9",
            "192.168.0.230"
        )));
        let list = table.list();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "Neri-a");
        assert_eq!(list[1].key, "room-b");
        assert_eq!(list[1].address, "192.168.0.230");
        assert_eq!(list[1].port, 40749);
    }

    #[test]
    fn ignores_other_versions_unreachable_addresses_and_unknown_removals() {
        let mut table = RoomTable::new(9);
        assert!(!table.apply(resolved("Neri-old", "room", None, "4", "192.168.0.2")));
        assert!(!table.apply(resolved("Neri-lo", "room", None, "9", "127.0.0.1")));
        let long = "r".repeat(65);
        assert!(!table.apply(resolved("Neri-long", &long, None, "9", "192.168.0.2")));
        assert!(!table.apply(Found::Removed("Neri-missing".into())));
        assert!(table.apply(resolved("Neri-x", "room", None, "9", "192.168.0.2")));
        assert!(table.apply(Found::Removed("Neri-x".into())));
        assert!(table.list().is_empty());
    }
}
