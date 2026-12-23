//! 本机标识：加密登录信息的密钥由它派生。跨机器不可复制、跨启动不变即可，不要求全球唯一。
//! 返回的字节一旦变了，已经保存的登录信息就解不开，改动取法时必须保证结果逐字节相同

pub fn read() -> Option<Vec<u8>> {
    system::read().filter(|id| !id.is_empty())
}

#[cfg(target_os = "linux")]
mod system {
    /// 没有 systemd 的发行版可能只有 D-Bus 自己生成的那份
    pub fn read() -> Option<Vec<u8>> {
        super::first_non_empty(&["/etc/machine-id", "/var/lib/dbus/machine-id"])
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::ffi::{c_char, c_void};
    use std::ptr::NonNull;

    use objc2_core_foundation::{CFRetained, CFString, CFType};

    /// 主板的 IOPlatformUUID，与 `ioreg -rd1 -c IOPlatformExpertDevice` 显示的相同
    pub fn read() -> Option<Vec<u8>> {
        let key = CFString::from_static_str("IOPlatformUUID");
        // SAFETY: 类名以 0 结尾；matching 由 IOServiceGetMatchingService 接管；
        // 取到的服务用完即释放；返回的属性所有权归调用方
        let value = unsafe {
            let matching = IOServiceMatching(c"IOPlatformExpertDevice".as_ptr());
            if matching.is_null() {
                return None;
            }
            let service = IOServiceGetMatchingService(0, matching);
            if service == 0 {
                return None;
            }
            let value = IORegistryEntryCreateCFProperty(service, &key, std::ptr::null(), 0);
            IOObjectRelease(service);
            CFRetained::from_raw(NonNull::new(value)?)
        };
        let uuid = value.downcast_ref::<CFString>()?;
        Some(uuid.to_string().into_bytes())
    }

    #[link(name = "IOKit", kind = "framework")]
    extern "C" {
        fn IOServiceMatching(name: *const c_char) -> *mut c_void;
        fn IOServiceGetMatchingService(main_port: u32, matching: *const c_void) -> u32;
        fn IORegistryEntryCreateCFProperty(
            entry: u32,
            key: &CFString,
            allocator: *const c_void,
            options: u32,
        ) -> *mut CFType;
        fn IOObjectRelease(object: u32) -> i32;
    }
}

#[cfg(target_os = "windows")]
mod system {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY};

    /// 主机名、用户名可变，MachineGuid 才是跨启动稳定的本机标识。直接读注册表，不启动 reg.exe：
    /// 那会在启动时闪出控制台窗口，也会被禁用命令行工具的组策略拦下
    pub fn read() -> Option<Vec<u8>> {
        let guid = winreg::RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey_with_flags(
                r"SOFTWARE\Microsoft\Cryptography",
                KEY_READ | KEY_WOW64_64KEY,
            )
            .and_then(|key| key.get_value::<String, _>("MachineGuid"));
        match guid {
            // 取法与以前解析 reg.exe 输出时一致，已有文件的密钥不变
            Ok(guid) => Some(guid.split_whitespace().last()?.as_bytes().to_vec()),
            Err(error) => {
                log::warn!(target: "security", "could not read MachineGuid: {error}");
                None
            }
        }
    }
}

#[cfg(any(target_os = "linux", test))]
fn first_non_empty<P: AsRef<std::path::Path>>(paths: &[P]) -> Option<Vec<u8>> {
    paths.iter().find_map(|path| {
        let id = std::fs::read_to_string(path).ok()?;
        let id = id.trim();
        (!id.is_empty()).then(|| id.as_bytes().to_vec())
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn machine_id_falls_back_to_the_dbus_copy() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing");
        let empty = dir.path().join("empty");
        let dbus = dir.path().join("dbus");
        std::fs::write(&empty, "\n").unwrap();
        std::fs::write(&dbus, "0123456789abcdef\n").unwrap();
        assert_eq!(
            super::first_non_empty(&[&missing, &empty, &dbus]).as_deref(),
            Some(b"0123456789abcdef".as_slice())
        );
        assert_eq!(super::first_non_empty(&[&missing, &empty]), None);
    }

    #[test]
    fn this_machine_has_a_stable_id() {
        // 容器和精简系统里可能真的没有 /etc/machine-id
        if cfg!(target_os = "linux") {
            return;
        }
        let id = super::read().expect("machine id");
        assert_eq!(super::read(), Some(id));
    }

    /// 以前是解析 ioreg 的输出，换成直接调用后必须逐字节相同，否则已保存的登录信息会解不开
    #[cfg(target_os = "macos")]
    #[test]
    fn the_id_matches_what_ioreg_prints() {
        let output = std::process::Command::new("ioreg")
            .args(["-rd1", "-c", "IOPlatformExpertDevice"])
            .output()
            .expect("run ioreg");
        let text = String::from_utf8_lossy(&output.stdout);
        let uuid = text
            .split("\"IOPlatformUUID\" = \"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .expect("IOPlatformUUID");
        assert_eq!(super::read().as_deref(), Some(uuid.as_bytes()));
    }
}
