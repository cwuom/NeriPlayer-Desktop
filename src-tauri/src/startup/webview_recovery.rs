//! 主窗口 WebView2 建不起来时按什么顺序自救。
//!
//! 反馈里见过 `0x8000FFFF`（E_UNEXPECTED，「灾难性故障」）：微软文档说这多半是运行时用不了
//! 数据目录（没有权限或内容坏了），并建议创建失败后从新建 Environment 开始重试。所以依次：
//! 1. 稍等后重建一次，躲开运行时正在更新、上一个浏览器进程还没退完这类偶发情况；
//! 2. 只对数据目录类的错误：把数据目录下的 `EBWebView` 改名挪开，让 WebView2 建一份新的；
//! 3. 只对 WebView2 报出的错误：关掉硬件加速重启一次；
//! 4. 都不行才说明原因退出。
//!
//! 这里只做判断与挪目录，建窗口和重启由 `main_window` 负责

use std::path::{Path, PathBuf};
use std::time::Duration;

/// WebView2 在数据目录下放浏览器配置（localStorage、Cookie、缓存）的子目录
pub const PROFILE_DIR_NAME: &str = "EBWebView";
const BACKUP_PREFIX: &str = "EBWebView.broken-";
/// 第一次失败后重建前等多久
pub const RETRY_DELAY: Duration = Duration::from_secs(1);
/// 同一数据目录下还有参数不同的浏览器进程时，每次等多久
pub const CONFLICT_DELAY: Duration = Duration::from_secs(2);
const CONFLICT_RETRIES: u32 = 3;

const E_UNEXPECTED: u32 = 0x8000_FFFF;
const E_ACCESSDENIED: u32 = 0x8007_0005;
const ERROR_FILE_NOT_FOUND: u32 = 0x8007_0002;
const ERROR_FILE_EXISTS: u32 = 0x8007_0050;
const ERROR_PRODUCT_UNINSTALLED: u32 = 0x8007_0666;
const ERROR_INVALID_STATE: u32 = 0x8007_139F;

/// 从错误原文里取出 HRESULT，形如 `WindowsError(Error { code: HRESULT(0x8000FFFF), .. })`
pub fn parse_hresult(error: &str) -> Option<u32> {
    let start = error.find("HRESULT(0x")? + "HRESULT(0x".len();
    let digits: String = error[start..]
        .chars()
        .take_while(char::is_ascii_hexdigit)
        .collect();
    u32::from_str_radix(&digits, 16).ok()
}

/// 只区分处理方式不同的几类
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreateFailure {
    /// 找不到运行时，或依赖的版本刚被卸载（运行时正在更新时也会这样）
    RuntimeMissing,
    /// 同一数据目录下还有参数不同的浏览器进程，多半是上一个进程留下、还没退完的
    OptionsConflict,
    /// 运行时用不了数据目录：没有权限、内容坏了，或同名文件占着位置
    UserData,
    /// WebView2 报出的其他错误
    Webview,
    /// 不是 WebView2 报的（比如原生窗口就没建起来），挪数据目录、改渲染方式都无关
    Other,
}

impl CreateFailure {
    pub fn classify(error: &str) -> Self {
        match parse_hresult(error) {
            Some(E_UNEXPECTED | E_ACCESSDENIED | ERROR_FILE_EXISTS) => Self::UserData,
            Some(ERROR_INVALID_STATE) => Self::OptionsConflict,
            Some(ERROR_FILE_NOT_FOUND | ERROR_PRODUCT_UNINSTALLED) => Self::RuntimeMissing,
            Some(_) => Self::Webview,
            // Tauri 检查到没装运行时直接返回的错误，不带 HRESULT
            None if error
                .to_ascii_lowercase()
                .contains("could not find the webview runtime") =>
            {
                Self::RuntimeMissing
            }
            None => Self::Other,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryStep {
    /// 等一会儿后重建（会新建 Environment）
    Retry(Duration),
    /// 把 `EBWebView` 挪到旁边后重建
    ResetProfile,
    /// 改用兼容渲染（关闭硬件加速）重启
    RestartInCompatibility,
    GiveUp,
}

/// 一次启动里的自救进度
#[derive(Debug)]
pub struct RecoveryPlan {
    retries: u32,
    conflict_waits: u32,
    can_reset_profile: bool,
    can_switch_rendering: bool,
    profile_reset: bool,
}

impl RecoveryPlan {
    /// `can_reset_profile`：这一轮失败里还没挪过数据目录（只有 Windows 有 `EBWebView`）；
    /// `can_switch_rendering`：当前是自动渲染，且没被启动参数指定
    pub fn new(can_reset_profile: bool, can_switch_rendering: bool) -> Self {
        Self {
            retries: 0,
            conflict_waits: 0,
            can_reset_profile,
            can_switch_rendering,
            profile_reset: false,
        }
    }

    pub fn next(&mut self, failure: CreateFailure) -> RecoveryStep {
        if failure == CreateFailure::OptionsConflict {
            // 换数据目录、换渲染方式都绕不开还在运行的旧进程，只能等它退出
            if self.conflict_waits < CONFLICT_RETRIES {
                self.conflict_waits += 1;
                return RecoveryStep::Retry(CONFLICT_DELAY);
            }
            return RecoveryStep::GiveUp;
        }
        if self.retries == 0 {
            self.retries += 1;
            return RecoveryStep::Retry(RETRY_DELAY);
        }
        // 挪目录会丢下数据目录里的东西（未完成的下载队列等），只在错误指向数据目录时才挪
        if failure == CreateFailure::UserData && self.can_reset_profile {
            self.can_reset_profile = false;
            return RecoveryStep::ResetProfile;
        }
        if matches!(failure, CreateFailure::UserData | CreateFailure::Webview)
            && self.can_switch_rendering
        {
            self.can_switch_rendering = false;
            return RecoveryStep::RestartInCompatibility;
        }
        RecoveryStep::GiveUp
    }

    /// 数据目录确实挪走了
    pub fn note_profile_reset(&mut self) {
        self.profile_reset = true;
    }

    pub fn has_tried_anything(&self) -> bool {
        self.retries > 0 || self.conflict_waits > 0 || self.profile_reset
    }

    /// 放弃时告诉用户已经自动试过什么，免得再去重复
    pub fn attempts_note(&self) -> Option<String> {
        let recreated = self.retries + self.conflict_waits;
        if recreated == 0 && !self.profile_reset {
            return None;
        }
        let mut zh = vec![format!("重新创建 {recreated} 次")];
        let mut en = vec![format!("recreated it {recreated} time(s)")];
        if self.profile_reset {
            zh.push("换了一份新的 WebView2 数据目录".into());
            en.push("started over with a fresh WebView2 data folder".into());
        }
        Some(format!(
            "已自动尝试：{}，仍然失败。\nAlready tried automatically: {}; it still failed.",
            zh.join("、"),
            en.join(", ")
        ))
    }
}

/// 放弃时的说明正文：错误原文、已尝试的自救，以及可以手动改名的数据目录
pub fn give_up_detail(error: &str, plan: &RecoveryPlan, profile_dir: Option<&Path>) -> String {
    let mut detail = error.to_string();
    if let Some(note) = plan.attempts_note() {
        detail.push_str("\n\n");
        detail.push_str(&note);
    }
    if let Some(dir) = profile_dir {
        detail.push_str(&format!(
            "\n\n也可以退出后把下面的 WebView2 数据目录改名（例如加上 .old）再打开。设置、歌单和播放记录\
             不在这个目录里；未完成的下载需要重新添加。\n\
             You can also rename the WebView2 data folder below (for example by adding .old) and start \
             again. Settings, playlists, and play history are not stored there; unfinished downloads \
             need to be added again.\n{}",
            dir.display()
        ));
    }
    detail
}

/// 这次要把 `EBWebView` 挪到哪里：与原目录同级，名字带上时间
pub fn backup_path(data_dir: &Path, stamp: &str) -> PathBuf {
    data_dir.join(format!("{BACKUP_PREFIX}{stamp}"))
}

/// 把 `data_dir` 下的 `EBWebView` 改名为 `backup`，WebView2 下次创建时会建一份新的。
/// 没有可挪的返回 `Ok(false)`。旧目录改名保留、也不自动清理：未完成的下载队列、一起听身份
/// 这类存在 localStorage 里的数据还在里面，要找回只能靠它
pub fn set_aside_profile(data_dir: &Path, backup: &Path) -> std::io::Result<bool> {
    let profile = data_dir.join(PROFILE_DIR_NAME);
    if std::fs::symlink_metadata(&profile).is_err() {
        return Ok(false);
    }
    std::fs::rename(&profile, backup)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 反馈截图里的原文
    const REPORTED: &str = "panicked at C:\\Users\\runneradmin\\.cargo\\registry\\src\\index.crates.io-1949cf8c6b5b557f\\tauri-2.12.1\\src\\app.rs:1444:11:\nFailed to setup app: runtime error: failed to create webview: WebView2 error: WindowsError(Error { code: HRESULT(0x8000FFFF), message: \"灾难性故障\" })";

    #[test]
    fn the_hresult_is_read_from_the_error_text() {
        assert_eq!(parse_hresult(REPORTED), Some(E_UNEXPECTED));
        assert_eq!(
            parse_hresult("WebView2 error: WindowsError(Error { code: HRESULT(0x8007139F) })"),
            Some(ERROR_INVALID_STATE)
        );
        assert_eq!(parse_hresult("failed to create webview: timeout"), None);
        assert_eq!(parse_hresult("HRESULT(0x)"), None);
    }

    #[test]
    fn failures_are_grouped_by_what_can_fix_them() {
        assert_eq!(CreateFailure::classify(REPORTED), CreateFailure::UserData);
        assert_eq!(
            CreateFailure::classify("WindowsError(Error { code: HRESULT(0x80070005) })"),
            CreateFailure::UserData
        );
        assert_eq!(
            CreateFailure::classify("WindowsError(Error { code: HRESULT(0x8007139f) })"),
            CreateFailure::OptionsConflict
        );
        assert_eq!(
            CreateFailure::classify("WindowsError(Error { code: HRESULT(0x80070002) })"),
            CreateFailure::RuntimeMissing
        );
        assert_eq!(
            CreateFailure::classify(
                "runtime error: Could not find the webview runtime, make sure it is installed"
            ),
            CreateFailure::RuntimeMissing
        );
        assert_eq!(
            CreateFailure::classify("WindowsError(Error { code: HRESULT(0x80004005) })"),
            CreateFailure::Webview
        );
        assert_eq!(
            CreateFailure::classify("runtime error: failed to create window"),
            CreateFailure::Other
        );
    }

    /// WebView2 报的其他错误与数据目录无关：不挪目录，只试兼容渲染
    #[test]
    fn other_webview_errors_never_touch_the_data_folder() {
        let mut plan = RecoveryPlan::new(true, true);
        let failure = CreateFailure::Webview;
        assert_eq!(plan.next(failure), RecoveryStep::Retry(RETRY_DELAY));
        assert_eq!(plan.next(failure), RecoveryStep::RestartInCompatibility);
        assert_eq!(plan.next(failure), RecoveryStep::GiveUp);
    }

    /// 原生窗口都没建起来：挪数据目录、改渲染方式都不相干，重建一次就放弃
    #[test]
    fn non_webview_errors_are_retried_once_and_change_nothing() {
        let mut plan = RecoveryPlan::new(true, true);
        assert_eq!(
            plan.next(CreateFailure::Other),
            RecoveryStep::Retry(RETRY_DELAY)
        );
        assert_eq!(plan.next(CreateFailure::Other), RecoveryStep::GiveUp);
    }

    /// 反馈里的 0x8000FFFF：先重建，再换数据目录，再关硬件加速，最后才放弃
    #[test]
    fn a_broken_data_folder_is_retried_reset_then_rendered_without_the_gpu() {
        let mut plan = RecoveryPlan::new(true, true);
        let failure = CreateFailure::UserData;
        assert_eq!(plan.next(failure), RecoveryStep::Retry(RETRY_DELAY));
        assert_eq!(plan.next(failure), RecoveryStep::ResetProfile);
        assert_eq!(plan.next(failure), RecoveryStep::RestartInCompatibility);
        assert_eq!(plan.next(failure), RecoveryStep::GiveUp);
        assert_eq!(plan.next(failure), RecoveryStep::GiveUp);
    }

    /// 兼容渲染下重启后又失败、数据目录这一轮已经挪过：重建一次就放弃，不会来回重启
    #[test]
    fn nothing_left_to_try_gives_up_after_one_retry() {
        let mut plan = RecoveryPlan::new(false, false);
        assert_eq!(
            plan.next(CreateFailure::UserData),
            RecoveryStep::Retry(RETRY_DELAY)
        );
        assert_eq!(plan.next(CreateFailure::UserData), RecoveryStep::GiveUp);
    }

    #[test]
    fn a_missing_runtime_is_retried_once_but_never_reset() {
        let mut plan = RecoveryPlan::new(true, true);
        assert_eq!(
            plan.next(CreateFailure::RuntimeMissing),
            RecoveryStep::Retry(RETRY_DELAY)
        );
        assert_eq!(
            plan.next(CreateFailure::RuntimeMissing),
            RecoveryStep::GiveUp
        );
    }

    /// 旧进程还占着数据目录：只等它退出，不去挪目录或改渲染方式
    #[test]
    fn a_conflicting_browser_process_is_waited_for_a_bounded_time() {
        let mut plan = RecoveryPlan::new(true, true);
        for _ in 0..CONFLICT_RETRIES {
            assert_eq!(
                plan.next(CreateFailure::OptionsConflict),
                RecoveryStep::Retry(CONFLICT_DELAY)
            );
        }
        assert_eq!(
            plan.next(CreateFailure::OptionsConflict),
            RecoveryStep::GiveUp
        );

        // 旧进程退出后换成别的错误，照常走后面的步骤
        let mut plan = RecoveryPlan::new(true, true);
        assert_eq!(
            plan.next(CreateFailure::OptionsConflict),
            RecoveryStep::Retry(CONFLICT_DELAY)
        );
        assert_eq!(
            plan.next(CreateFailure::UserData),
            RecoveryStep::Retry(RETRY_DELAY)
        );
        assert_eq!(
            plan.next(CreateFailure::UserData),
            RecoveryStep::ResetProfile
        );
    }

    #[test]
    fn the_give_up_text_lists_what_was_tried_and_where_the_folder_is() {
        let mut plan = RecoveryPlan::new(true, false);
        assert_eq!(plan.attempts_note(), None);
        assert!(!plan.has_tried_anything());
        plan.next(CreateFailure::UserData);
        plan.next(CreateFailure::UserData);
        plan.note_profile_reset();
        assert!(plan.has_tried_anything());

        let profile =
            Path::new("C:\\Users\\张三\\AppData\\Local\\moe.ouom.neriplayer.desktop\\EBWebView");
        let detail = give_up_detail(REPORTED, &plan, Some(profile));
        assert!(detail.starts_with(REPORTED));
        assert!(detail.contains("重新创建 1 次"));
        assert!(detail.contains("新的 WebView2 数据目录"));
        assert!(detail.contains("fresh WebView2 data folder"));
        assert!(detail.contains("未完成的下载需要重新添加"));
        assert!(detail.contains(&profile.display().to_string()));

        let bare = give_up_detail("boom", &RecoveryPlan::new(false, false), None);
        assert_eq!(bare, "boom");
    }

    /// 旧目录改名留在原处，之前挪开的备份也都保留：里面还有 localStorage 里的数据
    #[test]
    fn the_profile_is_moved_aside_and_earlier_backups_are_kept() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        let first = backup_path(root, "20261205-100000");
        assert_eq!(
            first.file_name().and_then(|name| name.to_str()),
            Some("EBWebView.broken-20261205-100000")
        );
        assert!(!set_aside_profile(root, &first).expect("nothing to move"));
        assert!(!first.exists());

        let profile = root.join(PROFILE_DIR_NAME);
        std::fs::create_dir_all(profile.join("Default/Local Storage")).expect("profile");
        std::fs::write(profile.join("Local State"), "{}").expect("state");
        assert!(set_aside_profile(root, &first).expect("moved"));
        assert!(!profile.exists());
        assert!(first.join("Local State").exists());

        std::fs::create_dir_all(&profile).expect("new profile");
        let second = backup_path(root, "20261205-110000");
        assert!(set_aside_profile(root, &second).expect("moved"));
        assert!(first.join("Local State").exists());
        assert!(second.exists());
        assert!(!profile.exists());
    }
}
