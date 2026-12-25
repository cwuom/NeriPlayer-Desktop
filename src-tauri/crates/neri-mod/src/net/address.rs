//! 判断地址是否属于本机或局域网，路由器后台、NAS 和本应用自己开的本地服务都在这个范围里

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use url::Host;

/// 域名解析到了本机或局域网，而模组没有这项权限
#[derive(Debug, Clone, Copy)]
pub struct LocalAddressRefused;

impl fmt::Display for LocalAddressRefused {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output.write_str("the address is on this device or the local network")
    }
}

impl std::error::Error for LocalAddressRefused {}

/// 交给解析器用：连过去之前逐个核对真实的地址
pub fn refuse_local(address: IpAddr) -> Result<(), LocalAddressRefused> {
    if is_local(address) {
        Err(LocalAddressRefused)
    } else {
        Ok(())
    }
}

pub(crate) fn is_local(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => is_local_v4(address),
        IpAddr::V6(address) => is_local_v6(address),
    }
}

/// 主机名是字面地址时直接判断；普通域名要等解析以后才知道落在哪里
pub(crate) fn is_local_host(host: &Host<&str>) -> bool {
    match host {
        Host::Ipv4(address) => is_local_v4(*address),
        Host::Ipv6(address) => is_local_v6(*address),
        Host::Domain(name) => {
            let name = name.trim_end_matches('.').to_ascii_lowercase();
            name == "localhost" || name.ends_with(".localhost") || name.ends_with(".local")
        }
    }
}

fn is_local_v4(address: Ipv4Addr) -> bool {
    let [first, second, ..] = address.octets();
    // 100.64/10 常见于 Tailscale 等组网工具；198.18/15 是代理软件的 Fake-IP，指向公网站点，不能拦
    let shared = first == 100 && second & 0xC0 == 0x40;
    address.is_loopback()
        || address.is_private()
        || address.is_link_local()
        || address.is_multicast()
        || address.is_broadcast()
        || first == 0
        || shared
}

fn is_local_v6(address: Ipv6Addr) -> bool {
    if let Some(mapped) = address.to_ipv4_mapped() {
        return is_local_v4(mapped);
    }
    let first = address.segments()[0];
    address.is_loopback()
        || address.is_unspecified()
        || address.is_multicast()
        // fe80::/10 只在一条线路上有效，fec0::/10 是旧的站内地址
        || first & 0xFF80 == 0xFE80
        // 家用网络只用 fd 开头的地址。fc 开头的没有分配给任何人，是代理软件的 IPv6 Fake-IP
        || first & 0xFF00 == 0xFD00
}
