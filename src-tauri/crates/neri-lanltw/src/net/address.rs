//! 本机在局域网里的地址（显示给其他成员手动加入用）。
//! 代理和 VPN 的 TUN 常接管默认路由，只按路由出口选会得到同网段设备连不上的虚拟网卡地址

use std::net::{IpAddr, Ipv4Addr, UdpSocket};

/// 虚拟网卡名前缀（小写）：TUN/TAP、隧道、热点与虚拟机网桥、容器、组网工具
const VIRTUAL_PREFIXES: [&str; 23] = [
    "utun",
    "tun",
    "tap",
    "ppp",
    "ipsec",
    "gif",
    "stf",
    "awdl",
    "llw",
    "anpi",
    "ap1",
    "bridge",
    "vmnet",
    "vboxnet",
    "vmware",
    "virtualbox",
    "docker",
    "br-",
    "veth",
    "virbr",
    "zt",
    "tailscale",
    "wg",
];

pub fn host_address() -> Option<String> {
    let interfaces = if_addrs::get_if_addrs().unwrap_or_default();
    let candidates = interfaces
        .iter()
        .map(|interface| (interface.name.as_str(), interface.is_p2p(), interface.ip()));
    choose(egress_address(), candidates).map(|address| address.to_string())
}

/// 按路由选出的出口地址，不实际发包
fn egress_address() -> Option<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    Some(socket.local_addr().ok()?.ip())
}

/// 先排除虚拟和不可达的接口；出口地址仍在其中就用它，否则按私网段挑。
/// 一个可用接口都没有时退回出口地址
fn choose<'a>(
    egress: Option<IpAddr>,
    interfaces: impl Iterator<Item = (&'a str, bool, IpAddr)>,
) -> Option<IpAddr> {
    let mut best: Option<(u8, Ipv4Addr)> = None;
    let mut egress_found = false;
    for (name, point_to_point, address) in interfaces {
        let IpAddr::V4(ip) = address else { continue };
        if point_to_point || !reachable(ip) || is_virtual(name) {
            continue;
        }
        egress_found |= egress == Some(address);
        let rank = private_rank(ip);
        if best.is_none_or(|(known, _)| rank < known) {
            best = Some((rank, ip));
        }
    }
    if egress_found {
        return egress;
    }
    best.map(|(_, ip)| IpAddr::V4(ip))
        .or_else(|| egress.filter(|ip| !ip.is_loopback() && !ip.is_unspecified()))
}

fn reachable(ip: Ipv4Addr) -> bool {
    !ip.is_loopback() && !ip.is_link_local() && !ip.is_unspecified()
}

fn is_virtual(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    VIRTUAL_PREFIXES
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

/// 家用网络最常见的网段优先
fn private_rank(ip: Ipv4Addr) -> u8 {
    match ip.octets() {
        [192, 168, ..] => 0,
        [10, ..] => 1,
        [172, second, ..] if (16..32).contains(&second) => 2,
        _ => 3,
    }
}

#[cfg(test)]
mod tests {
    use super::choose;
    use std::net::IpAddr;

    fn ip(value: &str) -> IpAddr {
        value.parse().unwrap()
    }

    #[test]
    fn skips_a_tun_that_owns_the_default_route() {
        let interfaces = [
            ("lo0", false, ip("127.0.0.1")),
            ("lo0", false, ip("172.30.245.75")),
            ("en0", false, ip("192.168.0.141")),
            ("utun199", true, ip("172.19.0.1")),
        ];
        assert_eq!(
            choose(Some(ip("172.19.0.1")), interfaces.into_iter()),
            Some(ip("192.168.0.141"))
        );
    }

    #[test]
    fn keeps_the_egress_address_when_it_is_a_real_interface() {
        let interfaces = [
            ("en0", false, ip("10.0.0.5")),
            ("en1", false, ip("192.168.1.9")),
            ("en0", false, ip("fe80::1")),
        ];
        assert_eq!(
            choose(Some(ip("10.0.0.5")), interfaces.into_iter()),
            Some(ip("10.0.0.5"))
        );
    }

    #[test]
    fn prefers_home_ranges_and_ignores_virtual_adapters() {
        let interfaces = [
            ("vEthernet (WSL)", false, ip("172.20.0.1")),
            ("docker0", false, ip("172.17.0.1")),
            ("Ethernet", false, ip("169.254.10.2")),
            ("Wi-Fi", false, ip("10.1.2.3")),
            ("WLAN", false, ip("192.168.31.20")),
        ];
        assert_eq!(
            choose(None, interfaces.into_iter()),
            Some(ip("192.168.31.20"))
        );
    }

    #[test]
    fn falls_back_to_the_egress_address_without_usable_interfaces() {
        let interfaces = [("utun3", true, ip("100.64.0.2"))];
        assert_eq!(
            choose(Some(ip("100.64.0.2")), interfaces.into_iter()),
            Some(ip("100.64.0.2"))
        );
        assert_eq!(choose(Some(ip("127.0.0.1")), std::iter::empty()), None);
    }
}
