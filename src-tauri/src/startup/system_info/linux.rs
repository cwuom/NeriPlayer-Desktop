//! Linux 的系统摘要：发行版、会话类型、桌面、安装方式与显卡驱动。
//! 界面显示不出来、托盘不见、闪烁这类反馈，几乎都要先问清这几项

use std::path::Path;

pub fn lines() -> Vec<String> {
    let env = |name: &str| std::env::var(name).unwrap_or_else(|_| "?".into());
    let release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let mut lines = vec![
        format!("distribution: {}", distribution(&release)),
        format!(
            "session: {} on {}",
            env("XDG_SESSION_TYPE"),
            env("XDG_CURRENT_DESKTOP"),
        ),
        format!("package: {}", package_kind()),
    ];
    if let Some(kernel) = first_line("/proc/sys/kernel/osrelease") {
        lines.push(format!("kernel: {kernel}"));
    }
    lines.extend(gpu_drivers(Path::new("/sys/class/drm")));
    if let Some(nvidia) = first_line("/proc/driver/nvidia/version") {
        lines.push(format!("nvidia: {nvidia}"));
    }
    lines
}

fn first_line(path: &str) -> Option<String> {
    let content = std::fs::read_to_string(path).ok()?;
    content.lines().next().map(str::to_string)
}

fn distribution(release: &str) -> &str {
    release
        .lines()
        .find_map(|line| line.strip_prefix("PRETTY_NAME="))
        .map_or("unknown", |name| name.trim_matches('"'))
}

fn package_kind() -> &'static str {
    if neri_common::flatpak::sandboxed() {
        "flatpak"
    } else if std::env::var_os("APPIMAGE").is_some() {
        "appimage"
    } else {
        "system"
    }
}

/// 每块显卡用的内核驱动；`card0-HDMI-A-1` 这类是接口，不是显卡
fn gpu_drivers(drm: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(drm) else {
        return Vec::new();
    };
    let mut lines: Vec<String> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let is_card = name
                .strip_prefix("card")
                .is_some_and(|index| index.chars().all(|digit| digit.is_ascii_digit()));
            if !is_card {
                return None;
            }
            let driver = std::fs::read_link(entry.path().join("device/driver")).ok()?;
            Some(format!(
                "gpu: {name} ({})",
                driver.file_name()?.to_string_lossy()
            ))
        })
        .collect();
    lines.sort();
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_distribution_is_read_from_os_release() {
        let release = "NAME=\"Ubuntu\"\nPRETTY_NAME=\"Ubuntu 26.04 LTS\"\nID=ubuntu\n";
        assert_eq!(distribution(release), "Ubuntu 26.04 LTS");
        assert_eq!(distribution(""), "unknown");
    }

    #[test]
    fn connectors_are_not_listed_as_graphics_cards() {
        let drm = tempfile::tempdir().expect("dir");
        for name in ["card1", "card1-HDMI-A-1", "renderD128", "version"] {
            let device = drm.path().join(name).join("device");
            std::fs::create_dir_all(&device).expect("device");
            std::os::unix::fs::symlink("/sys/bus/pci/drivers/amdgpu", device.join("driver"))
                .expect("driver");
        }
        assert_eq!(gpu_drivers(drm.path()), ["gpu: card1 (amdgpu)"]);
    }
}
