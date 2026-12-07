//! 房间与媒体服务的监听套接字：同一端口同时接受 IPv4 和 IPv6。
//! macOS 由系统广播本机主机名，记录里带 AAAA，成员可能拿 IPv6 地址来连

use std::io;
use std::net::{Ipv6Addr, SocketAddr};

use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::TcpListener;

const BACKLOG: i32 = 128;

/// 系统没有 IPv6 时退回只监听 IPv4
pub(crate) fn any_address() -> io::Result<TcpListener> {
    dual_stack().or_else(|_| ipv4_only())
}

fn dual_stack() -> io::Result<TcpListener> {
    let socket = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP))?;
    // Windows 默认只收 IPv6，要显式关掉才能同时接受 IPv4（以 IPv4 映射地址出现）
    socket.set_only_v6(false)?;
    listen(socket, SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0)))
}

fn ipv4_only() -> io::Result<TcpListener> {
    let socket = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?;
    listen(socket, SocketAddr::from(([0, 0, 0, 0], 0)))
}

fn listen(socket: Socket, address: SocketAddr) -> io::Result<TcpListener> {
    socket.bind(&address.into())?;
    socket.listen(BACKLOG)?;
    socket.set_nonblocking(true)?;
    TcpListener::from_std(socket.into())
}

#[cfg(test)]
mod tests {
    use super::any_address;
    use socket2::SockRef;

    #[tokio::test]
    async fn listens_on_both_families_with_one_socket() {
        let listener = any_address().unwrap();
        let address = listener.local_addr().unwrap();
        if address.is_ipv6() {
            assert!(address.ip().is_unspecified());
            assert!(!SockRef::from(&listener).only_v6().unwrap());
        } else {
            // 只有没有 IPv6 的系统才会走到这里
            assert!(std::net::TcpListener::bind("[::]:0").is_err());
        }
        assert_ne!(address.port(), 0);
    }
}
