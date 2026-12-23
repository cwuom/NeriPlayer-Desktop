//! 原生崩溃报告：访问违例、非法指令这类 SEH 异常不经过 Rust 的 panic 钩子，进程直接消失，
//! 用户只知道「打不开」，日志里也什么都没有。这里在系统结束进程前把异常码、出错模块与偏移、
//! 线程、渲染模式、系统与显卡信息和最近的日志写进 crashes/ 目录，并记进启动守护，
//! 下次启动时据此判断要不要换渲染方式。只做记录，处理仍交给系统（WER）

/// 写进报告与启动守护的崩溃摘要
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NativeCrash {
    pub code: u32,
    pub address: usize,
    /// 出错地址所在模块的完整路径与基址
    pub module: Option<(String, usize)>,
    /// 访问违例时：0 读、1 写、8 执行（DEP），以及被访问的地址
    pub access: Option<(usize, usize)>,
    pub thread_id: u32,
    pub thread_name: Option<String>,
}

pub fn exception_name(code: u32) -> &'static str {
    match code {
        0xC000_0005 => "EXCEPTION_ACCESS_VIOLATION",
        0xC000_001D => "EXCEPTION_ILLEGAL_INSTRUCTION",
        0xC000_0096 => "EXCEPTION_PRIV_INSTRUCTION",
        0xC000_00FD => "EXCEPTION_STACK_OVERFLOW",
        0xC000_0094 => "EXCEPTION_INT_DIVIDE_BY_ZERO",
        0xC000_0006 => "EXCEPTION_IN_PAGE_ERROR",
        0xC000_0135 => "STATUS_DLL_NOT_FOUND",
        0xC000_0139 => "STATUS_ENTRYPOINT_NOT_FOUND",
        0xC000_0409 => "STATUS_STACK_BUFFER_OVERRUN",
        0xC000_0374 => "STATUS_HEAP_CORRUPTION",
        0xC000_041D => "STATUS_FATAL_USER_CALLBACK_EXCEPTION",
        0xE06D_7363 => "C++ exception",
        0x8000_0003 => "EXCEPTION_BREAKPOINT",
        _ => "unknown exception",
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

impl NativeCrash {
    /// 一行摘要：`0xC0000005 EXCEPTION_ACCESS_VIOLATION in avcodec-61.dll+0x1a2b (thread ffmpeg-preload)`
    pub fn summary(&self) -> String {
        let location = match &self.module {
            Some((path, base)) => format!(
                "{}+{:#x}",
                file_name(path),
                self.address.wrapping_sub(*base)
            ),
            None => format!("{:#x}", self.address),
        };
        let thread = self
            .thread_name
            .as_deref()
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.thread_id.to_string());
        format!(
            "{:#010X} {} in {location} (thread {thread})",
            self.code,
            exception_name(self.code)
        )
    }

    fn access_line(&self) -> Option<String> {
        let (kind, target) = self.access?;
        let action = match kind {
            0 => "reading",
            1 => "writing",
            8 => "executing",
            _ => "accessing",
        };
        Some(format!("{action} address {target:#x}"))
    }
}

/// 报告正文，格式与 panic 崩溃报告一致，调试页与诊断报告都能直接列出
pub fn format_report(
    crash: &NativeCrash,
    app_version: &str,
    time: &str,
    stage: &str,
    graphics: &str,
    system: &str,
    recent_logs: &[String],
) -> String {
    let mut report = format!(
        "NeriPlayer Desktop crash report (native)\nversion: {app_version}\ntime: {time}\nstage: {stage}\ngraphics: {graphics}\nexception: {}\n",
        crash.summary()
    );
    if let Some(access) = crash.access_line() {
        report.push_str(&format!("access: {access}\n"));
    }
    if let Some((path, base)) = &crash.module {
        report.push_str(&format!("module: {path} (base {base:#x})\n"));
    }
    report.push_str(&format!(
        "address: {:#x}\n\nsystem:\n{system}\n",
        crash.address
    ));
    report.push_str("\nrecent logs (oldest first):\n");
    for line in recent_logs {
        report.push_str(line);
        report.push('\n');
    }
    report
}

#[cfg(windows)]
pub use imp::install;

/// 其他平台的原生崩溃由系统自己的崩溃报告收集
#[cfg(not(windows))]
pub fn install(_app_version: &'static str) {}

#[cfg(windows)]
mod imp {
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
    use std::sync::OnceLock;

    use windows_sys::Win32::Foundation::{
        CloseHandle, LocalFree, EXCEPTION_ACCESS_VIOLATION, HANDLE,
    };
    use windows_sys::Win32::System::Diagnostics::Debug::{
        SetUnhandledExceptionFilter, EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS,
    };
    use windows_sys::Win32::System::LibraryLoader::{
        GetModuleFileNameW, GetModuleHandleExW, GetModuleHandleW, GetProcAddress,
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    };
    use windows_sys::Win32::System::Threading::{
        CreateThread, GetCurrentThreadId, OpenThread, WaitForSingleObject,
        THREAD_QUERY_LIMITED_INFORMATION,
    };

    use super::{format_report, NativeCrash};
    use crate::startup::guard::{self, FailureKind};

    /// 写报告最多等这么久；堆被破坏时写报告的线程可能卡在分配上，不能拖住进程退出
    const WRITE_TIMEOUT_MS: u32 = 5_000;
    /// 写报告线程的栈：格式化与读注册表用不了这么多，留足余量
    const WRITER_STACK_BYTES: usize = 512 * 1024;
    const RECENT_LOG_LINES: usize = 80;

    static APP_VERSION: OnceLock<&'static str> = OnceLock::new();
    static HANDLING: AtomicBool = AtomicBool::new(false);
    static CODE: AtomicU32 = AtomicU32::new(0);
    static ADDRESS: AtomicUsize = AtomicUsize::new(0);
    static ACCESS_KIND: AtomicUsize = AtomicUsize::new(usize::MAX);
    static ACCESS_TARGET: AtomicUsize = AtomicUsize::new(0);
    static THREAD_ID: AtomicU32 = AtomicU32::new(0);

    pub fn install(app_version: &'static str) {
        let _ = APP_VERSION.set(app_version);
        // SAFETY: 过滤函数签名与系统要求一致，进程生命周期内一直有效
        unsafe {
            SetUnhandledExceptionFilter(Some(filter));
        }
    }

    /// 崩溃线程上只做不分配内存的事：记下现场，另起一个系统线程去写文件。
    /// 栈溢出时这里只剩很少的栈，堆也可能已经坏了，所以格式化和写盘都不放在这个线程上
    unsafe extern "system" fn filter(info: *const EXCEPTION_POINTERS) -> i32 {
        if HANDLING.swap(true, Ordering::AcqRel) {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        // SAFETY: 系统传入的异常信息在过滤函数返回前有效；空指针时跳过
        unsafe {
            if let Some(record) = info.as_ref().and_then(|info| info.ExceptionRecord.as_ref()) {
                let code = record.ExceptionCode as u32;
                CODE.store(code, Ordering::Release);
                ADDRESS.store(record.ExceptionAddress as usize, Ordering::Release);
                if code == EXCEPTION_ACCESS_VIOLATION as u32 && record.NumberParameters >= 2 {
                    ACCESS_KIND.store(record.ExceptionInformation[0], Ordering::Release);
                    ACCESS_TARGET.store(record.ExceptionInformation[1], Ordering::Release);
                }
            }
            THREAD_ID.store(GetCurrentThreadId(), Ordering::Release);
            let writer = CreateThread(
                std::ptr::null(),
                WRITER_STACK_BYTES,
                Some(write_report_thread),
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
            );
            if !writer.is_null() {
                WaitForSingleObject(writer, WRITE_TIMEOUT_MS);
                CloseHandle(writer);
            }
        }
        EXCEPTION_CONTINUE_SEARCH
    }

    unsafe extern "system" fn write_report_thread(_: *mut core::ffi::c_void) -> u32 {
        // 写报告本身出错不能再引发一次崩溃
        let _ = std::panic::catch_unwind(write_report);
        0
    }

    fn write_report() {
        let address = ADDRESS.load(Ordering::Acquire);
        let thread_id = THREAD_ID.load(Ordering::Acquire);
        let access_kind = ACCESS_KIND.load(Ordering::Acquire);
        let crash = NativeCrash {
            code: CODE.load(Ordering::Acquire),
            address,
            module: module_at(address),
            access: (access_kind != usize::MAX)
                .then(|| (access_kind, ACCESS_TARGET.load(Ordering::Acquire))),
            thread_id,
            thread_name: thread_description(thread_id),
        };
        let stage = match (crate::startup::has_started(), guard::is_ready()) {
            (_, true) => "running",
            (true, false) => "startup (window created, interface not ready)",
            (false, false) => "startup (before the window was created)",
        };
        let logs = crate::logging::try_recent_log_lines(RECENT_LOG_LINES).unwrap_or_default();
        let now = chrono::Local::now();
        let report = format_report(
            &crash,
            APP_VERSION.get().copied().unwrap_or("unknown"),
            &now.format("%Y-%m-%d %H:%M:%S%.3f").to_string(),
            stage,
            &guard::describe_active_mode(),
            crate::startup::system_info::collected(),
            &logs,
        );
        let dir = crate::logging::crash_dir();
        let _ = std::fs::create_dir_all(&dir);
        let name = format!("crash-{}-native.txt", now.format("%Y%m%d-%H%M%S%.3f"));
        let _ = std::fs::write(dir.join(name), report);
        crate::logging::rotate_crash_reports(&dir);
        guard::record_failure(FailureKind::NativeCrash, &crash.summary());
    }

    fn module_at(address: usize) -> Option<(String, usize)> {
        let mut module = std::ptr::null_mut();
        // SAFETY: 按地址查模块且不增加引用计数；缓冲区长度与传入的大小一致
        unsafe {
            let found = GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
                    | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                address as *const u16,
                &mut module,
            );
            if found == 0 || module.is_null() {
                return None;
            }
            let mut buffer = vec![0u16; 1_024];
            let length = GetModuleFileNameW(module, buffer.as_mut_ptr(), buffer.len() as u32);
            let path = String::from_utf16_lossy(&buffer[..length as usize]);
            Some((path, module as usize))
        }
    }

    type GetThreadDescriptionFn = unsafe extern "system" fn(HANDLE, *mut *mut u16) -> i32;

    /// Windows 10 1607（LTSB 2016、Server 2016）的 kernel32 没有导出这个函数，只在 KernelBase 里有。
    /// 静态导入会让整个程序在这些系统上启动不了，所以运行时再找
    fn get_thread_description() -> Option<GetThreadDescriptionFn> {
        [
            windows_sys::w!("kernel32.dll"),
            windows_sys::w!("kernelbase.dll"),
        ]
        .into_iter()
        .find_map(|module| {
            // SAFETY: 模块名是以 NUL 结尾的常量；两个模块在进程里一直加载着
            let address = unsafe {
                let module = GetModuleHandleW(module);
                if module.is_null() {
                    return None;
                }
                GetProcAddress(module, c"GetThreadDescription".as_ptr().cast())
            }?;
            // SAFETY: 导出函数的签名与 GetThreadDescriptionFn 一致
            Some(unsafe {
                std::mem::transmute::<unsafe extern "system" fn() -> isize, GetThreadDescriptionFn>(
                    address,
                )
            })
        })
    }

    /// Rust 用 SetThreadDescription 给线程起的名字，比如 ffmpeg-preload、cpal-playback-control
    fn thread_description(thread_id: u32) -> Option<String> {
        let get_thread_description = get_thread_description()?;
        // SAFETY: 句柄与系统分配的字符串只在本函数里用，最后释放
        unsafe {
            let thread = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, thread_id);
            if thread.is_null() {
                return None;
            }
            let mut text = std::ptr::null_mut();
            let result = get_thread_description(thread, &mut text);
            CloseHandle(thread);
            if result < 0 || text.is_null() {
                return None;
            }
            let mut length = 0;
            while *text.add(length) != 0 {
                length += 1;
            }
            let name = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
            LocalFree(text.cast());
            Some(name)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{exception_name, format_report, NativeCrash};

    fn crash_in_ffmpeg() -> NativeCrash {
        NativeCrash {
            code: 0xC000_0005,
            address: 0x7ff6_1000_1a2b,
            module: Some((
                "C:\\Program Files\\NeriPlayer\\ffmpeg\\avcodec-61.dll".into(),
                0x7ff6_1000_0000,
            )),
            access: Some((0, 0x10)),
            thread_id: 4242,
            thread_name: Some("ffmpeg-preload".into()),
        }
    }

    #[test]
    fn summary_names_the_exception_module_offset_and_thread() {
        assert_eq!(
            crash_in_ffmpeg().summary(),
            "0xC0000005 EXCEPTION_ACCESS_VIOLATION in avcodec-61.dll+0x1a2b (thread ffmpeg-preload)"
        );
    }

    #[test]
    fn summary_falls_back_to_the_raw_address_and_thread_id() {
        let crash = NativeCrash {
            code: 0xC000_001D,
            address: 0x1234,
            thread_id: 77,
            thread_name: Some(String::new()),
            ..NativeCrash::default()
        };
        assert_eq!(
            crash.summary(),
            "0xC000001D EXCEPTION_ILLEGAL_INSTRUCTION in 0x1234 (thread 77)"
        );
    }

    #[test]
    fn report_carries_everything_needed_to_reply_to_a_bug_report() {
        let report = format_report(
            &crash_in_ffmpeg(),
            "1.2.3",
            "2026-12-05 10:00:00.000",
            "startup (window created, interface not ready)",
            "Auto (Default)",
            "os: Windows 11 IoT Enterprise LTSC (EnterpriseS)\ngpu: AMD Radeon(TM) Graphics",
            &["1 [startup] [INFO] launching".into()],
        );
        assert!(report.starts_with("NeriPlayer Desktop crash report (native)\nversion: 1.2.3\n"));
        assert!(report.contains("stage: startup (window created, interface not ready)"));
        assert!(report.contains("graphics: Auto (Default)"));
        assert!(report.contains("access: reading address 0x10"));
        assert!(report.contains("module: C:\\Program Files\\NeriPlayer\\ffmpeg\\avcodec-61.dll"));
        assert!(report.contains("gpu: AMD Radeon(TM) Graphics"));
        assert!(report.ends_with("1 [startup] [INFO] launching\n"));
    }

    #[test]
    fn well_known_codes_have_names() {
        assert_eq!(exception_name(0xC000_00FD), "EXCEPTION_STACK_OVERFLOW");
        assert_eq!(exception_name(0xE06D_7363), "C++ exception");
        assert_eq!(exception_name(0x1234), "unknown exception");
    }
}
