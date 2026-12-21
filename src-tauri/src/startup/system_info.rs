//! 系统、处理器、显卡与 WebView 环境的摘要，写进启动日志、崩溃报告和诊断报告。
//! 「某类电脑上打不开」这类反馈，靠它们才分得清是系统版本、显卡驱动还是 WebView 的问题

use std::sync::OnceLock;

static SUMMARY: OnceLock<String> = OnceLock::new();

const NOT_COLLECTED: &str = "system info: not collected yet";

/// 多行摘要；第一次调用时收集，之后直接返回缓存
pub fn summary() -> &'static str {
    SUMMARY.get_or_init(collect)
}

/// 启动一开始就在后台收集，建窗阶段的原生崩溃也能带上系统信息
pub fn prefetch() {
    let _ = std::thread::Builder::new()
        .name("system-info".into())
        .spawn(|| {
            summary();
        });
}

/// 崩溃路径用：只读已收集好的摘要。崩溃若发生在收集过程中，再去 `get_or_init`
/// 同一线程会死锁、别的线程会一直等到超时，报告就写不出来了
pub fn collected() -> &'static str {
    cached_or_placeholder(&SUMMARY)
}

fn cached_or_placeholder(cell: &OnceLock<String>) -> &str {
    cell.get().map_or(NOT_COLLECTED, String::as_str)
}

fn collect() -> String {
    let mut lines = vec![format!(
        "platform: {} {}",
        std::env::consts::OS,
        std::env::consts::ARCH
    )];
    lines.extend(platform_lines());
    lines.join("\n")
}

/// 注册表里的 ProductName 在 Windows 11 上仍写着 Windows 10，按构建号改正
pub fn windows_product_label(product_name: &str, build: u32) -> String {
    if build >= 22_000 {
        product_name.replacen("Windows 10", "Windows 11", 1)
    } else {
        product_name.to_string()
    }
}

/// 长期服务频道（LTSC/LTSB）的版本号以 S 结尾：没有应用商店，常被精简，驱动和运行库也不随系统更新
pub fn is_long_term_servicing(edition_id: &str) -> bool {
    matches!(
        edition_id,
        "EnterpriseS" | "EnterpriseSN" | "IoTEnterpriseS" | "IoTEnterpriseSK"
    )
}

/// 没装显卡驱动时只有微软基本显示适配器，所有渲染都在 CPU 上做
pub fn is_basic_display_adapter(description: &str) -> bool {
    description
        .to_ascii_lowercase()
        .contains("microsoft basic display adapter")
}

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux::lines as platform_lines;
#[cfg(windows)]
use registry::lines as platform_lines;

#[cfg(windows)]
mod registry {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ};
    use winreg::RegKey;

    use super::{is_basic_display_adapter, is_long_term_servicing, windows_product_label};

    /// 显示适配器设备类
    const DISPLAY_CLASS: &str =
        r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";

    pub fn lines() -> Vec<String> {
        let machine = RegKey::predef(HKEY_LOCAL_MACHINE);
        let mut lines = Vec::new();
        lines.push(os_line(&machine));
        if let Some(cpu) = cpu_line(&machine) {
            lines.push(cpu);
        }
        lines.extend(gpu_lines(&machine));
        lines.push(match tauri::webview_version() {
            Ok(version) => format!("webview2: {version}"),
            Err(error) => format!("webview2: unavailable ({error})"),
        });
        lines
    }

    fn os_line(machine: &RegKey) -> String {
        let Ok(key) = machine
            .open_subkey_with_flags(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", KEY_READ)
        else {
            return "os: unknown".into();
        };
        let text = |name: &str| key.get_value::<String, _>(name).unwrap_or_default();
        let build: u32 = text("CurrentBuildNumber").parse().unwrap_or(0);
        let revision: u32 = key.get_value("UBR").unwrap_or(0);
        let edition = text("EditionID");
        let mut line = format!(
            "os: {} {} (build {build}.{revision}, edition {edition})",
            windows_product_label(&text("ProductName"), build),
            text("DisplayVersion"),
        );
        if is_long_term_servicing(&edition) {
            line.push_str(" [LTSC]");
        }
        line
    }

    fn cpu_line(machine: &RegKey) -> Option<String> {
        let key = machine
            .open_subkey_with_flags(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", KEY_READ)
            .ok()?;
        let name: String = key.get_value("ProcessorNameString").unwrap_or_default();
        let vendor: String = key.get_value("VendorIdentifier").unwrap_or_default();
        let threads = std::thread::available_parallelism()
            .map(|count| count.get())
            .unwrap_or(0);
        Some(format!(
            "cpu: {} ({vendor}, {threads} threads)",
            name.trim()
        ))
    }

    /// 每块显卡的名称、驱动版本与日期；驱动太旧是 WebView2 黑屏、打不开最常见的原因
    fn gpu_lines(machine: &RegKey) -> Vec<String> {
        let Ok(class) = machine.open_subkey_with_flags(DISPLAY_CLASS, KEY_READ) else {
            return vec!["gpu: unknown".into()];
        };
        let mut lines: Vec<String> = class
            .enum_keys()
            .flatten()
            .filter(|name| name.chars().all(|c| c.is_ascii_digit()))
            .filter_map(|name| class.open_subkey_with_flags(&name, KEY_READ).ok())
            .filter_map(|adapter| {
                let description: String = adapter.get_value("DriverDesc").ok()?;
                let version: String = adapter.get_value("DriverVersion").unwrap_or_default();
                let date: String = adapter.get_value("DriverDate").unwrap_or_default();
                let provider: String = adapter.get_value("ProviderName").unwrap_or_default();
                let mut line = format!("gpu: {description} (driver {version}, {date}, {provider})");
                if is_basic_display_adapter(&description) {
                    line.push_str(" [no vendor driver installed]");
                }
                Some(line)
            })
            .collect();
        lines.dedup();
        if lines.is_empty() {
            lines.push("gpu: none reported".into());
        }
        lines
    }
}

/// macOS 的版本与硬件信息由系统自己的报告给出
#[cfg(target_os = "macos")]
fn platform_lines() -> Vec<String> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::{
        cached_or_placeholder, is_basic_display_adapter, is_long_term_servicing, summary,
        windows_product_label, NOT_COLLECTED,
    };
    use std::sync::{mpsc, OnceLock};

    #[test]
    fn windows_11_is_named_by_its_build_number() {
        assert_eq!(
            windows_product_label("Windows 10 IoT Enterprise LTSC", 26_100),
            "Windows 11 IoT Enterprise LTSC"
        );
        assert_eq!(
            windows_product_label("Windows 10 Enterprise LTSC", 19_044),
            "Windows 10 Enterprise LTSC"
        );
    }

    #[test]
    fn long_term_servicing_editions_are_flagged() {
        assert!(is_long_term_servicing("EnterpriseS"));
        assert!(is_long_term_servicing("IoTEnterpriseS"));
        assert!(!is_long_term_servicing("Enterprise"));
        assert!(!is_long_term_servicing("Professional"));
    }

    #[test]
    fn the_fallback_display_adapter_is_recognised() {
        assert!(is_basic_display_adapter("Microsoft Basic Display Adapter"));
        assert!(!is_basic_display_adapter("AMD Radeon(TM) Graphics"));
    }

    #[test]
    fn summary_always_names_the_platform() {
        assert!(summary().starts_with("platform: "));
    }

    #[test]
    fn crash_paths_do_not_wait_for_a_collection_in_progress() {
        static CELL: OnceLock<String> = OnceLock::new();
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let collector = std::thread::spawn(move || {
            CELL.get_or_init(|| {
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                "platform: test".into()
            });
        });
        started_rx.recv().unwrap();
        assert_eq!(cached_or_placeholder(&CELL), NOT_COLLECTED);
        release_tx.send(()).unwrap();
        collector.join().unwrap();
        assert_eq!(cached_or_placeholder(&CELL), "platform: test");
    }
}
