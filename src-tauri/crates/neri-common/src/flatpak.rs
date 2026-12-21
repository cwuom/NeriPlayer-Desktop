//! 是否运行在 Flatpak 沙箱里：沙箱内看不到宿主的 autostart、RealtimeKit 与包管理器，要换别的途径

use std::path::Path;

/// Flatpak 在每个沙箱里都放这个文件，不受启动时环境变量被清空的影响
const INFO_FILE: &str = "/.flatpak-info";

pub fn sandboxed() -> bool {
    cfg!(target_os = "linux") && Path::new(INFO_FILE).exists()
}

/// 沙箱内的应用 ID；导出的 desktop 文件以它命名
pub fn app_id() -> Option<String> {
    std::env::var("FLATPAK_ID").ok().filter(|id| !id.is_empty())
}
