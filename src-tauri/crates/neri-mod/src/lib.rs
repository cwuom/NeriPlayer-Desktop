//! 模组系统。脚本在单独的进程里执行，碰不到应用的文件、账号和网络；
//! 每一次越界的请求都由这里核对授权以后代做。与 Android 端使用同一套接口，手机上的模组可以直接装

mod broker;
mod engine;
mod heap;
mod isolate;
mod manager;
pub mod manifest;
mod net;
pub mod pack;
mod runtime;
mod sandbox;
mod store;
mod transforms;

pub use broker::Wish;
pub use engine::Failure;
pub use manager::{
    Environment, HostRequest, LogLine, ModHost, Mods, Preview, QrCode, QrState, Vault, WebLogin,
};
pub use net::{refuse_local, HttpClients, LocalAddressRefused};
pub use runtime::{codes, json, CallError, Caller, Json, Pending, Place};
pub use sandbox::{run_sandbox, ProcessLauncher, SANDBOX_ARGUMENT};
pub use store::{InstalledMod, LxMode, ModAccountCard, ModHalt, LX_HOST};
