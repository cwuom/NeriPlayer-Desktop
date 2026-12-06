//! 局域网一起听的网络层：WebSocket 服务端/客户端、会话媒体服务、上游中继和房间发现。
//! 这一层只搬运文本和字节，协议语义在上层

mod address;
pub mod clock;
pub mod discovery;
mod listen;
pub mod media_server;
pub mod relay;
pub mod spool;
pub mod ws_client;
pub mod ws_server;

pub use address::host_address;
