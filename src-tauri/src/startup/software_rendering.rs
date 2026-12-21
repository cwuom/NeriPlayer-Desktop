//! Linux 上的兼容渲染：让 WebKitGTK 用 Mesa 的软件实现，绕开坏掉的显卡驱动。
//!
//! WebKitGTK 的 web 进程一启动就要建 EGL 显示，建不出来直接 abort；只关 DMA-BUF 或合成都绕不开，
//! 得换掉底下的 GL 实现。能用的开关都是环境变量，要在 GTK 与 WebKit 初始化之前设置，
//! 应用之后拉起的程序（浏览器、文件管理器）也会继承

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::guard::GraphicsMode;

/// 由应用设置的变量名，逗号分隔。应用内重启会把环境原样传给新进程，靠它分清哪些是用户自己设的
const SET_BY_APP_ENV: &str = "NERI_SOFTWARE_RENDERING_VARS";
/// glvnd 查找 EGL 驱动描述文件的目录，最后一个是 NixOS 的
const EGL_VENDOR_DIRS: [&str; 3] = [
    "/etc/glvnd/egl_vendor.d",
    "/usr/share/glvnd/egl_vendor.d",
    "/run/opengl-driver/share/glvnd/egl_vendor.d",
];

/// 在 GTK/WebKit 初始化之前调用
pub fn apply(mode: GraphicsMode) {
    for name in inherited(std::env::var(SET_BY_APP_ENV).ok().as_deref()) {
        std::env::remove_var(name);
    }
    std::env::remove_var(SET_BY_APP_ENV);
    if mode != GraphicsMode::Compatibility {
        return;
    }
    let mesa = find_mesa_vendor(EGL_VENDOR_DIRS.iter().map(Path::new));
    let mut set_by_app = Vec::new();
    for (name, value) in variables(mesa.as_deref()) {
        // 用户自己设的优先
        if std::env::var_os(name).is_none() {
            std::env::set_var(name, value);
            set_by_app.push(name);
        }
    }
    std::env::set_var(SET_BY_APP_ENV, set_by_app.join(","));
}

/// 只认本模块会设置的变量，不按外来的值去删别的环境变量
fn inherited(recorded: Option<&str>) -> Vec<&'static str> {
    let recorded: Vec<&str> = recorded.unwrap_or_default().split(',').collect();
    variables(Some(Path::new("")))
        .into_iter()
        .map(|(name, _)| name)
        .filter(|name| recorded.contains(name))
        .collect()
}

fn variables(mesa_vendor: Option<&Path>) -> Vec<(&'static str, &OsStr)> {
    let on = OsStr::new("1");
    let mut variables = vec![
        ("LIBGL_ALWAYS_SOFTWARE", on),
        ("__GLX_VENDOR_LIBRARY_NAME", OsStr::new("mesa")),
        // 软件渲染没有 GPU 缓冲区可以共享
        ("WEBKIT_DISABLE_DMABUF_RENDERER", on),
        ("WEBKIT_SKIA_ENABLE_CPU_RENDERING", on),
    ];
    // 不指定的话 glvnd 会先加载出问题的那个驱动（NVIDIA 排在 Mesa 前面）
    if let Some(vendor) = mesa_vendor {
        variables.push(("__EGL_VENDOR_LIBRARY_FILENAMES", vendor.as_os_str()));
    }
    variables
}

fn find_mesa_vendor<'a>(dirs: impl IntoIterator<Item = &'a Path>) -> Option<PathBuf> {
    dirs.into_iter().find_map(|dir| {
        std::fs::read_dir(dir)
            .ok()?
            .flatten()
            .map(|entry| entry.path())
            .find(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "json")
                    && path
                        .file_name()
                        .is_some_and(|name| name.to_string_lossy().contains("mesa"))
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_variables_set_by_the_app_are_dropped_after_a_restart() {
        assert_eq!(
            inherited(Some(
                "LIBGL_ALWAYS_SOFTWARE,PATH,__EGL_VENDOR_LIBRARY_FILENAMES"
            )),
            ["LIBGL_ALWAYS_SOFTWARE", "__EGL_VENDOR_LIBRARY_FILENAMES"]
        );
        assert!(inherited(None).is_empty());
        assert!(inherited(Some("")).is_empty());
    }

    #[test]
    fn the_mesa_driver_is_picked_over_other_vendors() {
        let missing = tempfile::tempdir().expect("dir");
        let vendors = tempfile::tempdir().expect("dir");
        for name in ["10_nvidia.json", "50_mesa.json", "60_mesa.txt"] {
            std::fs::write(vendors.path().join(name), "{}").expect("vendor file");
        }
        assert_eq!(
            find_mesa_vendor([missing.path(), vendors.path()]),
            Some(vendors.path().join("50_mesa.json"))
        );
        assert_eq!(find_mesa_vendor([missing.path()]), None);
    }

    #[test]
    fn the_vendor_file_is_only_forced_when_mesa_is_installed() {
        let names = |vendor: Option<&Path>| {
            variables(vendor)
                .into_iter()
                .map(|(name, _)| name)
                .collect::<Vec<_>>()
        };
        assert!(!names(None).contains(&"__EGL_VENDOR_LIBRARY_FILENAMES"));
        assert!(names(Some(Path::new("/x.json"))).contains(&"__EGL_VENDOR_LIBRARY_FILENAMES"));
    }
}
