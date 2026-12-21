//! 房间与媒体服务的监听套接字：同一端口同时接受 IPv4 和 IPv6。
//! macOS 由系统广播本机主机名，记录里带 AAAA，成员可能拿 IPv6 地址来连

use std::future::Future;
use std::io;
use std::net::{Ipv6Addr, SocketAddr};
use std::time::Duration;

use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::{TcpListener, TcpStream};

const BACKLOG: i32 = 128;
const ACCEPT_RETRY: Duration = Duration::from_millis(100);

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

/// 等下一条连接。出错多半是对端已复位或文件描述符暂时用完，监听套接字仍然有效：
/// 稍等再接，否则房间还在广播，却再也没人进得来
pub(crate) async fn accept(listener: &TcpListener) -> TcpStream {
    retry_accept(|| listener.accept()).await.0
}

async fn retry_accept<T, F>(mut accept: impl FnMut() -> F) -> T
where
    F: Future<Output = io::Result<T>>,
{
    let mut failing = false;
    loop {
        match accept().await {
            Ok(accepted) => return accepted,
            Err(error) => {
                // 描述符用完时每次重试都会失败，一轮只记一条
                if !std::mem::replace(&mut failing, true) {
                    log::warn!(target: "lan", "accept failed, retrying: {error}");
                }
                tokio::time::sleep(ACCEPT_RETRY).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{any_address, retry_accept};
    use socket2::SockRef;
    use std::io;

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

    #[tokio::test]
    async fn accepting_survives_transient_errors() {
        let mut results = vec![
            Ok(7),
            Err(io::Error::from(io::ErrorKind::ConnectionAborted)),
            Err(io::Error::other("too many open files")),
        ];
        let accepted = retry_accept(|| std::future::ready(results.pop().unwrap())).await;
        assert_eq!(accepted, 7);
        assert!(results.is_empty());
    }
}
