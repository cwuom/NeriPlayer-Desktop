//! 本地封面由页面经 asset 协议直接读文件，tauri.conf.json 里只写了主目录和常见挂载点。
//! 用户放在别处（例如 D 盘）的音乐文件夹和下载文件夹在这里逐个放行，移出曲库的下次启动不再放行

use std::path::{Component, Path, PathBuf};
use tauri::{AppHandle, Manager, Runtime};

/// 盘符根目录和 `/` 不放行：页面不需要、也不该能读整个盘。
/// 路径先解析到真实位置，指向根目录的链接一样会被拦下
fn scoped_folder(folder: &Path) -> Option<PathBuf> {
    if !folder.is_absolute() {
        return None;
    }
    let real = std::fs::canonicalize(folder).ok()?;
    let has_name = real
        .components()
        .any(|part| matches!(part, Component::Normal(_)));
    (real.is_dir() && (has_name || is_network_share(&real))).then_some(real)
}

/// `\\server\share` 本身没有上级目录，但它是一个共享文件夹，不是整个盘
fn is_network_share(path: &Path) -> bool {
    use std::path::Prefix;
    matches!(
        path.components().next(),
        Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..))
    )
}

/// 文件夹不在（移动硬盘没插）时不处理。真实路径在这里先取好：
/// Tauri 放行时一直占着作用域的锁，失联的网络盘会让所有封面一起等
pub fn allow_folder<R: Runtime>(app: &AppHandle<R>, folder: &Path) {
    let Some(real) = scoped_folder(folder) else {
        return;
    };
    if let Err(error) = app.asset_protocol_scope().allow_directory(&real, true) {
        log::warn!(target: "local-library", "could not open {} to the page: {error}", real.display());
    }
}

pub fn allow_folders<R: Runtime>(
    app: &AppHandle<R>,
    folders: impl IntoIterator<Item = impl AsRef<Path>>,
) {
    for folder in folders {
        allow_folder(app, folder.as_ref());
    }
}

/// 启动时放行曲库文件夹和自定义下载文件夹；慢盘不能拖住启动，在后台线程做
pub fn allow_configured_folders(app: &AppHandle, download_dir: String) {
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("asset-scope".into())
        .spawn(move || {
            allow_folder(&app, Path::new(&download_dir));
            allow_folders(&app, neri_library::library::local_index::folder_paths());
        });
    if let Err(error) = spawned {
        log::error!(target: "local-library", "could not open the music folders to the page: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri::test::{mock_builder, mock_context, noop_assets, MockRuntime};

    fn app() -> tauri::App<MockRuntime> {
        mock_builder()
            .build(mock_context(noop_assets()))
            .expect("mock app")
    }

    fn cover(root: &Path, folder: &str) -> PathBuf {
        let album = root.join(folder).join("Album");
        std::fs::create_dir_all(&album).expect("album folder");
        let cover = album.join("cover.jpg");
        std::fs::write(&cover, b"jpg").expect("cover");
        cover
    }

    #[test]
    fn only_the_configured_folders_are_open_to_the_page() {
        let root = tempfile::tempdir().expect("temp dir");
        let library = cover(root.path(), "Music");
        let downloads = cover(root.path(), "Downloads [1]");
        let lookalike = cover(root.path(), "Music2");
        let beside = root.path().join("notes.txt");
        std::fs::write(&beside, b"private").expect("notes");

        let app = app();
        let scope = app.asset_protocol_scope();
        assert!(!scope.is_allowed(&library), "nothing is open before");

        allow_folders(
            app.handle(),
            [root.path().join("Music"), root.path().join("Downloads [1]")],
        );
        assert!(scope.is_allowed(&library));
        assert!(scope.is_allowed(&downloads));
        assert!(!scope.is_allowed(&lookalike));
        assert!(!scope.is_allowed(&beside));
        assert!(!scope.is_allowed(root.path().join("Music").join("..").join("notes.txt")));
    }

    #[test]
    fn a_folder_removed_from_the_library_is_closed_after_the_next_start() {
        let root = tempfile::tempdir().expect("temp dir");
        let kept = cover(root.path(), "Kept");
        let removed = cover(root.path(), "Removed");
        let first = app();
        allow_folders(
            first.handle(),
            [root.path().join("Kept"), root.path().join("Removed")],
        );
        assert!(first.asset_protocol_scope().is_allowed(&removed));

        let next = app();
        allow_folders(next.handle(), [root.path().join("Kept")]);
        assert!(next.asset_protocol_scope().is_allowed(&kept));
        assert!(!next.asset_protocol_scope().is_allowed(&removed));
    }

    #[test]
    fn whole_drives_missing_and_relative_folders_stay_closed() {
        let root = tempfile::tempdir().expect("temp dir");
        let drive = root.path().ancestors().last().expect("drive root");
        assert_eq!(scoped_folder(drive), None);
        assert_eq!(
            scoped_folder(&std::fs::canonicalize(drive).expect("real root")),
            None
        );
        assert_eq!(scoped_folder(Path::new("")), None);
        assert_eq!(scoped_folder(Path::new("Music")), None);
        assert_eq!(scoped_folder(&root.path().join("missing")), None);
        let file = root.path().join("song.mp3");
        std::fs::write(&file, b"mp3").expect("song");
        assert_eq!(scoped_folder(&file), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_the_root_is_still_the_root() {
        let root = tempfile::tempdir().expect("temp dir");
        let link = root.path().join("everything");
        std::os::unix::fs::symlink("/", &link).expect("symlink");
        assert_eq!(scoped_folder(&link), None);
    }

    #[cfg(windows)]
    #[test]
    fn a_shared_folder_is_not_a_drive() {
        assert!(is_network_share(Path::new(r"\\nas\music")));
        assert!(is_network_share(Path::new(r"\\?\UNC\nas\music")));
        assert!(!is_network_share(Path::new(r"D:\")));
        assert!(!is_network_share(Path::new(r"\\?\D:\")));
    }
}
