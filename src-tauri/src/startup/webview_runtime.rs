//! 这台电脑上没有可用的 WebView2 运行时（被卸载、精简系统、只装给了别的用户）时，问用户要不要
//! 现在装上。微软的常青版引导程序约 2 MB，不提权运行时只给当前用户安装，不需要管理员权限，
//! 安装时显示它自己的进度窗口。下载回来先核对是不是微软签名的，核对通过才运行

use super::WEBVIEW2_DOWNLOAD_URL;

/// 引导程序实际只有几 MB，超出很多说明拿到的不是它
#[cfg(windows)]
const MAX_BOOTSTRAPPER_BYTES: usize = 32 * 1024 * 1024;
const TRUSTED_PUBLISHER: &str = "Microsoft Corporation";

/// 签名证书上的名称是不是微软
pub fn is_trusted_publisher(name: &str) -> bool {
    name.trim() == TRUSTED_PUBLISHER
}

pub fn install_prompt() -> String {
    "NeriPlayer 需要 Microsoft Edge WebView2 Runtime 来显示界面，但这台电脑上没有找到可用的版本。\n\n\
     是否现在从微软官网下载并安装？下载约 2 MB，安装需要一两分钟，期间会显示微软的安装窗口，\
     装好后 NeriPlayer 会接着打开。\n\n\
     NeriPlayer needs the Microsoft Edge WebView2 Runtime to show its interface, but no usable \
     copy was found on this computer.\n\n\
     Download and install it from Microsoft now? The download is about 2 MB and installing takes \
     a minute or two with Microsoft's own progress window; NeriPlayer opens once it is done."
        .into()
}

/// 用户不装或者没装成功时的说明
pub fn unavailable_message(reason: Option<&str>) -> String {
    let mut message = String::from(
        "NeriPlayer 无法启动\nNeriPlayer cannot start\n\n\
         这台电脑上没有可用的 Microsoft Edge WebView2 Runtime。\n\
         The Microsoft Edge WebView2 Runtime is not available on this computer.",
    );
    if let Some(reason) = reason {
        message.push_str(&format!(
            "\n\n自动安装没有成功 / Automatic installation failed:\n{reason}"
        ));
    }
    message.push_str(&format!(
        "\n\n请从微软官网下载安装后再打开 NeriPlayer：\n\
         Please install it from Microsoft and start NeriPlayer again:\n{WEBVIEW2_DOWNLOAD_URL}"
    ));
    message
}

/// 在建 Tauri 应用之前调用：Tauri 建应用时就记下了运行时在不在，装好之后不用重启。
/// 运行时可用时什么也不做；刚装好时返回一行要写进日志的说明（此时日志还没初始化）。
/// 用户不装或没装成功时说明原因后结束进程
#[cfg(windows)]
pub fn ensure_installed() -> Option<String> {
    let missing = match tauri::webview_version() {
        Ok(_) => return None,
        Err(error) => error.to_string(),
    };
    if !platform::ask_yes_no(&install_prompt()) {
        super::show_failure_dialog(unavailable_message(None));
        std::process::exit(1);
    }
    match install() {
        Ok(version) => Some(format!(
            "WebView2 Runtime was missing ({missing}); installed {version}"
        )),
        Err(reason) => {
            eprintln!("WebView2 Runtime installation failed: {reason}");
            super::show_failure_dialog(unavailable_message(Some(&reason)));
            std::process::exit(1);
        }
    }
}

#[cfg(not(windows))]
pub fn ensure_installed() -> Option<String> {
    None
}

#[cfg(windows)]
fn install() -> Result<String, String> {
    use std::io::Write;
    use std::os::windows::fs::OpenOptionsExt;
    use std::time::Duration;

    /// 只允许别人读（`FILE_SHARE_READ`），不允许改写、删除或改名
    const SHARE_READ_ONLY: u32 = 0x0000_0001;

    let bytes = tauri::async_runtime::block_on(download(WEBVIEW2_DOWNLOAD_URL))?;
    // 每次装都用一个新建的随机名目录，用完连同安装程序一起删掉
    let dir = tempfile::Builder::new()
        .prefix("NeriPlayer-WebView2-")
        .tempdir()
        .map_err(|error| format!("could not create a temporary folder: {error}"))?;
    let installer = dir.path().join("MicrosoftEdgeWebview2Setup.exe");
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&installer)
        .and_then(|mut file| file.write_all(&bytes))
        .map_err(|error| format!("{}: {error}", installer.display()))?;
    // 验签之前就锁住文件，直到安装程序退出：校验的和运行的一定是同一份
    let locked = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(SHARE_READ_ONLY)
        .open(&installer)
        .map_err(|error| format!("{}: {error}", installer.display()))?;
    platform::verify_publisher(&installer, &locked)?;
    // 不加 /silent：让微软的安装窗口显示进度，用户知道在发生什么
    let status = std::process::Command::new(&installer)
        .arg("/install")
        .status()
        .map_err(|error| format!("could not run the installer: {error}"))?;
    drop(locked);
    // 安装程序退出后，运行时的注册信息可能还要一会儿才出现
    let mut version = Err(String::new());
    super::wait_until(
        || {
            version = tauri::webview_version().map_err(|error| error.to_string());
            version.is_ok()
        },
        Duration::from_secs(10),
        Duration::from_millis(500),
    );
    version.map_err(|error| {
        format!("still unavailable after the installer exited with {status}: {error}")
    })
}

#[cfg(windows)]
async fn download(url: &str) -> Result<Vec<u8>, String> {
    use std::time::Duration;

    let client = reqwest::Client::builder()
        // 包括跳转在内都只走 HTTPS
        .https_only(true)
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|error| error.to_string())?;
    let mut response = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|error| format!("download failed: {error}"))?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| format!("download failed: {error}"))?
    {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > MAX_BOOTSTRAPPER_BYTES {
            return Err("the download is much larger than the WebView2 installer".into());
        }
    }
    Ok(bytes)
}

#[cfg(windows)]
mod platform {
    use std::fs::File;
    use std::path::Path;
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Security::Cryptography::{
        CertGetNameStringW, CERT_NAME_SIMPLE_DISPLAY_TYPE,
    };
    use windows_sys::Win32::Security::WinTrust::{
        WTHelperGetProvCertFromChain, WTHelperGetProvSignerFromChain,
        WTHelperProvDataFromStateData, WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2,
        WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO, WTD_CHOICE_FILE, WTD_REVOKE_NONE,
        WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, IDYES, MB_ICONWARNING, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO,
    };

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// 此时还没有任何窗口，直接在主线程弹
    pub fn ask_yes_no(message: &str) -> bool {
        let (text, caption) = (wide(message), wide("NeriPlayer"));
        // SAFETY: 两个字符串都以 0 结尾，在调用期间有效；无父窗口
        unsafe {
            MessageBoxW(
                null_mut(),
                text.as_ptr(),
                caption.as_ptr(),
                MB_YESNO | MB_ICONWARNING | MB_SETFOREGROUND | MB_TOPMOST,
            ) == IDYES
        }
    }

    /// Authenticode 签名有效、证书链受 Windows 信任，并且签名者是微软。
    /// 通过已经打开的 `file` 读内容，校验的就是之后要运行的那一份
    pub fn verify_publisher(path: &Path, file: &File) -> Result<(), String> {
        use std::os::windows::ffi::OsStrExt;
        use std::os::windows::io::AsRawHandle;

        let path_wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut file = WINTRUST_FILE_INFO {
            cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
            pcwszFilePath: path_wide.as_ptr(),
            hFile: file.as_raw_handle() as HANDLE,
            ..Default::default()
        };
        let mut data = WINTRUST_DATA {
            cbStruct: size_of::<WINTRUST_DATA>() as u32,
            dwUIChoice: WTD_UI_NONE,
            fdwRevocationChecks: WTD_REVOKE_NONE,
            dwUnionChoice: WTD_CHOICE_FILE,
            Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
            dwStateAction: WTD_STATEACTION_VERIFY,
            ..Default::default()
        };
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        // SAFETY: data、file 与路径在两次调用期间都有效；VERIFY 打开的状态由下面的 CLOSE 释放
        let status = unsafe {
            WinVerifyTrust(
                null_mut(),
                &mut action,
                (&mut data as *mut WINTRUST_DATA).cast(),
            )
        };
        let signer = if status == 0 {
            // SAFETY: 校验通过时状态数据有效，在 CLOSE 之前读
            unsafe { leaf_signer_name(data.hWVTStateData) }
        } else {
            None
        };
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        // SAFETY: 同上，释放 VERIFY 打开的状态
        unsafe {
            WinVerifyTrust(
                null_mut(),
                &mut action,
                (&mut data as *mut WINTRUST_DATA).cast(),
            );
        }
        if status != 0 {
            return Err(format!(
                "the installer's signature is not valid ({:#010x})",
                status as u32
            ));
        }
        match signer {
            Some(name) if super::is_trusted_publisher(&name) => Ok(()),
            Some(name) => Err(format!("the installer is signed by {name}, not Microsoft")),
            None => Err("could not read who signed the installer".into()),
        }
    }

    /// 读签名证书链里第一张（签名者自己的）证书上的名称
    ///
    /// # Safety
    /// `state` 必须是 `WTD_STATEACTION_VERIFY` 成功后、`WTD_STATEACTION_CLOSE` 之前的状态数据
    unsafe fn leaf_signer_name(state: HANDLE) -> Option<String> {
        let provider = WTHelperProvDataFromStateData(state);
        if provider.is_null() {
            return None;
        }
        let signer = WTHelperGetProvSignerFromChain(provider, 0, 0, 0);
        if signer.is_null() {
            return None;
        }
        let cert = WTHelperGetProvCertFromChain(signer, 0);
        if cert.is_null() || (*cert).pCert.is_null() {
            return None;
        }
        let context = (*cert).pCert;
        let length = CertGetNameStringW(
            context,
            CERT_NAME_SIMPLE_DISPLAY_TYPE,
            0,
            null(),
            null_mut(),
            0,
        );
        if length <= 1 {
            return None;
        }
        let mut buffer = vec![0u16; length as usize];
        let written = CertGetNameStringW(
            context,
            CERT_NAME_SIMPLE_DISPLAY_TYPE,
            0,
            null(),
            buffer.as_mut_ptr(),
            length,
        );
        let end = (written as usize).saturating_sub(1).min(buffer.len());
        Some(String::from_utf16_lossy(&buffer[..end]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_microsoft_signed_installers_are_run() {
        assert!(is_trusted_publisher("Microsoft Corporation"));
        assert!(is_trusted_publisher(" Microsoft Corporation "));
        assert!(!is_trusted_publisher("Microsoft Corporation Ltd"));
        assert!(!is_trusted_publisher("microsoft corporation"));
        assert!(!is_trusted_publisher(""));
    }

    #[test]
    fn the_messages_explain_the_download_in_both_languages() {
        let prompt = install_prompt();
        assert!(prompt.contains("WebView2"));
        assert!(prompt.contains("是否现在"));
        assert!(prompt.contains("Download and install"));

        let declined = unavailable_message(None);
        assert!(declined.contains(WEBVIEW2_DOWNLOAD_URL));
        assert!(!declined.contains("Automatic installation failed"));

        let failed = unavailable_message(Some("download failed: timed out"));
        assert!(failed.contains("download failed: timed out"));
        assert!(failed.contains(WEBVIEW2_DOWNLOAD_URL));
    }
}
