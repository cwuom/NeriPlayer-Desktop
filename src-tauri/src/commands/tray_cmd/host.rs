//! Linux 桌面有没有地方显示托盘图标。
//!
//! 图标由桌面面板（StatusNotifier 协议）或 X11 旧式系统托盘显示，libappindicator 两条路都会试，都没有时
//! 它不报错，图标只是不出现：没装扩展的 GNOME、没有状态栏的平铺合成器就是这样。这时再把窗口收进托盘，
//! 用户看到的就是应用凭空消失了。面板会随登录、重启先后出现，所以每次现查，不缓存

use std::time::Duration;

use x11rb::protocol::xproto::ConnectionExt as _;
use zbus::blocking::connection::Builder;
use zbus::blocking::fdo::DBusProxy;
use zbus::blocking::Proxy;
use zbus::names::BusName;

const WATCHER_NAME: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
/// 在关闭窗口时查询，面板卡住也不能把关闭拖住
const QUERY_TIMEOUT: Duration = Duration::from_millis(500);

/// 查不出来时按有托盘处理：误判成没有会让「关闭到托盘」变成退出，正在放的歌就停了
pub fn present() -> bool {
    let notifier = status_notifier_host().unwrap_or_else(|error| {
        log::warn!(target: "tray", "could not look for a tray host, assuming there is one: {error}");
        true
    });
    notifier || (uses_x11() && legacy_tray_owner().unwrap_or(true))
}

fn status_notifier_host() -> zbus::Result<bool> {
    let connection = Builder::session()?.method_timeout(QUERY_TIMEOUT).build()?;
    let watcher = BusName::try_from(WATCHER_NAME)?;
    if !DBusProxy::new(&connection)?.name_has_owner(watcher)? {
        return Ok(false);
    }
    let watcher = Proxy::new(&connection, WATCHER_NAME, WATCHER_PATH, WATCHER_NAME)?;
    // 有的面板没有实现这个属性；协议服务都在了，图标多半也能显示
    Ok(watcher
        .get_property("IsStatusNotifierHostRegistered")
        .unwrap_or(true))
}

/// 旧式托盘图标（GtkStatusIcon）只在 GTK 走 X11 时才有
fn uses_x11() -> bool {
    let backend = std::env::var("GDK_BACKEND").unwrap_or_default();
    std::env::var_os("DISPLAY").is_some()
        && (std::env::var_os("WAYLAND_DISPLAY").is_none() || backend.starts_with("x11"))
}

/// 系统托盘规范：托盘程序占有 `_NET_SYSTEM_TRAY_S<屏幕号>` 这个选区
fn legacy_tray_owner() -> Result<bool, Box<dyn std::error::Error>> {
    let (connection, screen) = x11rb::connect(None)?;
    let name = format!("_NET_SYSTEM_TRAY_S{screen}");
    let atom = connection
        .intern_atom(false, name.as_bytes())?
        .reply()?
        .atom;
    let owner = connection.get_selection_owner(atom)?.reply()?.owner;
    Ok(owner != x11rb::NONE)
}
