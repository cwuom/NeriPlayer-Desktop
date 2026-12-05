//! 局域网一起听的网络层：WebSocket 服务端/客户端、会话媒体服务、上游中继和房间发现。
//! 这一层只搬运文本和字节，协议语义在上层

pub mod clock;
pub mod discovery;
pub mod media_server;
pub mod relay;
pub mod spool;
pub mod ws_client;
pub mod ws_server;

/// 本机在局域网里的地址（显示给其他成员手动加入用）：按路由选出的出口地址，不实际发包
pub fn host_address() -> Option<String> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    let address = socket.local_addr().ok()?.ip();
    (!address.is_loopback() && !address.is_unspecified()).then(|| address.to_string())
}
