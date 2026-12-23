//! AppImage 的运行环境。启动脚本会把包内的库、GTK 模块和数据目录写进环境变量，这些只该给应用自己用：
//! 系统里的程序带着它们启动会加载到包里的旧版库，轻则报错，重则打不开（链接点了没反应）

use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::process::Command;

/// 启动脚本为应用自己定下的值，不带包内路径，看内容认不出来
const APP_ONLY: [&str; 6] = [
    "APPDIR",
    "APPIMAGE",
    "ARGV0",
    "OWD",
    "GDK_BACKEND",
    "GTK_THEME",
];

/// 从 AppImage 里启动系统程序用的命令；不是 AppImage 时与 `Command::new` 相同
pub fn system_command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    if let Some(app_dir) = app_dir() {
        for (name, value) in without_app_dir(std::env::vars_os(), &app_dir) {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
    }
    command
}

/// 正在从 AppImage 运行时返回它解开后的目录
pub fn app_dir() -> Option<OsString> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    std::env::var_os("APPDIR").filter(|dir| !dir.is_empty())
}

/// 从别的 AppImage（终端、启动器、文件管理器）里打开本应用时，会继承那个 AppImage 的 `APPIMAGE` 与
/// `APPDIR`。照着它们认，应用内更新会把别人的文件换成 NeriPlayer，开机自启也会登记到别人头上。
/// 要在 main() 一开始、起任何线程之前调用
pub fn forget_foreign_environment() {
    if !cfg!(target_os = "linux") {
        return;
    }
    let inherited = std::env::var_os("APPIMAGE").is_some() || std::env::var_os("APPDIR").is_some();
    if !inherited {
        return;
    }
    let ours = std::env::current_exe().is_ok_and(|exe| runs_from(&exe, app_dir().as_deref()));
    if !ours {
        for name in ["APPIMAGE", "APPDIR", "ARGV0", "OWD"] {
            std::env::remove_var(name);
        }
    }
}

fn runs_from(exe: &Path, app_dir: Option<&OsStr>) -> bool {
    let Some(app_dir) = app_dir.map(Path::new) else {
        return false;
    };
    let resolve = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    resolve(exe).starts_with(resolve(app_dir))
}

/// 需要改动的变量：去掉指向包内的部分，剩下的留给系统程序；什么都不剩就整个去掉（None）
fn without_app_dir(
    variables: impl IntoIterator<Item = (OsString, OsString)>,
    app_dir: &OsStr,
) -> Vec<(OsString, Option<OsString>)> {
    let Some(app_dir) = app_dir.to_str().map(|dir| dir.trim_end_matches('/')) else {
        return Vec::new();
    };
    let inside = |entry: &str| {
        entry
            .strip_prefix(app_dir)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    variables
        .into_iter()
        .filter_map(|(name, value)| {
            if APP_ONLY.iter().any(|known| name == *known) {
                return Some((name, None));
            }
            let text = value.to_str()?;
            if !text.split(':').any(inside) {
                return None;
            }
            let rest: Vec<&str> = text
                .split(':')
                .filter(|entry| !entry.is_empty() && !inside(entry))
                .collect();
            let rest = (!rest.is_empty()).then(|| OsString::from(rest.join(":")));
            Some((name, rest))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cleaned(variables: &[(&str, &str)]) -> Vec<(String, Option<String>)> {
        let variables = variables
            .iter()
            .map(|(name, value)| (OsString::from(name), OsString::from(value)));
        without_app_dir(variables, OsStr::new("/tmp/.mount_NeriPl/"))
            .into_iter()
            .map(|(name, value)| {
                (
                    name.into_string().unwrap(),
                    value.map(|value| value.into_string().unwrap()),
                )
            })
            .collect()
    }

    #[test]
    fn system_programs_do_not_see_the_bundled_libraries() {
        let changes = cleaned(&[
            (
                "LD_LIBRARY_PATH",
                "/tmp/.mount_NeriPl/usr/lib/:/tmp/.mount_NeriPl/lib64/:/opt/cuda/lib",
            ),
            (
                "PATH",
                "/tmp/.mount_NeriPl/usr/bin/:/usr/local/bin:/usr/bin",
            ),
            ("GTK_PATH", "/tmp/.mount_NeriPl//usr/lib/gtk-3.0"),
            ("GDK_BACKEND", "x11"),
            ("APPDIR", "/tmp/.mount_NeriPl"),
            ("HOME", "/home/user"),
            // 名字只是开头相同的另一个目录
            ("OTHER", "/tmp/.mount_NeriPlus/usr/lib"),
        ]);
        let expected = [
            ("LD_LIBRARY_PATH", Some("/opt/cuda/lib")),
            ("PATH", Some("/usr/local/bin:/usr/bin")),
            ("GTK_PATH", None),
            ("GDK_BACKEND", None),
            ("APPDIR", None),
        ];
        assert_eq!(
            changes,
            expected.map(|(name, value)| (name.to_string(), value.map(str::to_string)))
        );
    }

    #[test]
    fn an_empty_leftover_entry_is_dropped() {
        // LD_LIBRARY_PATH 里的空项表示当前目录，不能留给系统程序
        assert_eq!(
            cleaned(&[("LD_LIBRARY_PATH", "/tmp/.mount_NeriPl/usr/lib:")]),
            vec![("LD_LIBRARY_PATH".to_string(), None)]
        );
    }

    #[test]
    fn only_an_executable_inside_the_app_dir_counts_as_this_appimage() {
        let mounted = tempfile::tempdir().unwrap();
        let bin = mounted.path().join("usr/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let exe = bin.join("neri-player-desktop");
        std::fs::write(&exe, b"").unwrap();
        assert!(runs_from(&exe, Some(mounted.path().as_os_str())));

        let other = tempfile::tempdir().unwrap();
        assert!(!runs_from(&exe, Some(other.path().as_os_str())));
        // 只继承到 APPIMAGE、没有 APPDIR，认不出是自己
        assert!(!runs_from(&exe, None));
    }
}
