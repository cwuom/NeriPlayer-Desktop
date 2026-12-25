//! 脚本引擎万一有漏洞，也拿不到比管道更多的东西。
//! 这是引擎之外的第二层：系统不支持时照常运行，脚本本来就碰不到文件和网络

/// 在读第一条消息之前调用，此后进程不能再打开文件、联网或启动别的程序
pub(super) fn apply() {
    // 脚本里的 `Date` 要用时区，系统第一次用到时才去读那个文件，之后就读不到了
    #[cfg(unix)]
    prepare_time_zone();
    #[cfg(target_os = "macos")]
    macos::apply();
    #[cfg(target_os = "linux")]
    linux::apply();
    #[cfg(target_os = "windows")]
    windows::apply();
}

/// 引擎用的是 C 库的 `localtime_r`
#[cfg(unix)]
fn prepare_time_zone() {
    let mut parts = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: 两个指针在调用期间都有效
    unsafe { libc::localtime_r(&0, parts.as_mut_ptr()) };
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::{c_char, c_int, CStr};
    use std::ptr;

    extern "C" {
        fn sandbox_init(profile: *const c_char, flags: u64, error: *mut *mut c_char) -> c_int;
        fn sandbox_free_error(error: *mut c_char);
    }

    const NAMED: u64 = 1;
    /// `kSBXProfilePureComputation`：只剩已经打开的描述符
    const PURE_COMPUTATION: &CStr = c"pure-computation";

    pub(super) fn apply() {
        let mut error = ptr::null_mut();
        // SAFETY: 参数都是有效的指针，出错时的说明由系统分配，按要求还回去
        unsafe {
            if sandbox_init(PURE_COMPUTATION.as_ptr(), NAMED, &mut error) != 0 && !error.is_null() {
                sandbox_free_error(error);
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    /// 不许做的事。只列出会碰到外面的那些：要是写成“只许做这些”，换个 glibc 版本就可能起不来
    const DENIED: &[libc::c_long] = &[
        libc::SYS_openat,
        #[cfg(target_arch = "x86_64")]
        libc::SYS_open,
        #[cfg(target_arch = "x86_64")]
        libc::SYS_creat,
        libc::SYS_openat2,
        libc::SYS_socket,
        libc::SYS_socketpair,
        libc::SYS_connect,
        libc::SYS_bind,
        libc::SYS_execve,
        libc::SYS_execveat,
        #[cfg(target_arch = "x86_64")]
        libc::SYS_fork,
        #[cfg(target_arch = "x86_64")]
        libc::SYS_vfork,
        libc::SYS_ptrace,
        libc::SYS_process_vm_readv,
        libc::SYS_process_vm_writev,
        libc::SYS_unlinkat,
        libc::SYS_renameat2,
        libc::SYS_linkat,
        libc::SYS_symlinkat,
        libc::SYS_mkdirat,
        libc::SYS_mount,
        libc::SYS_bpf,
        libc::SYS_io_uring_setup,
        libc::SYS_userfaultfd,
        libc::SYS_keyctl,
    ];

    const fn statement(code: u32, k: u32) -> libc::sock_filter {
        libc::sock_filter {
            code: code as u16,
            jt: 0,
            jf: 0,
            k,
        }
    }

    pub(super) fn apply() {
        #[cfg(target_arch = "x86_64")]
        const ARCH: u32 = 0xC000_003E;
        #[cfg(target_arch = "aarch64")]
        const ARCH: u32 = 0xC000_00B7;
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        return;

        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        // SAFETY: 过滤程序在系统调用期间一直有效
        unsafe {
            let load = libc::BPF_LD | libc::BPF_W | libc::BPF_ABS;
            let equals = libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K;
            let answer = libc::BPF_RET | libc::BPF_K;
            let mut program = vec![
                statement(load, 4),
                libc::sock_filter {
                    code: equals as u16,
                    jt: 1,
                    jf: 0,
                    k: ARCH,
                },
                statement(answer, libc::SECCOMP_RET_ALLOW),
                statement(load, 0),
            ];
            for call in DENIED {
                program.push(libc::sock_filter {
                    code: equals as u16,
                    jt: 0,
                    jf: 1,
                    k: *call as u32,
                });
                program.push(statement(
                    answer,
                    libc::SECCOMP_RET_ERRNO | libc::EPERM as u32,
                ));
            }
            program.push(statement(answer, libc::SECCOMP_RET_ALLOW));
            let filter = libc::sock_fprog {
                len: program.len() as u16,
                filter: program.as_mut_ptr(),
            };
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) == 0 {
                libc::prctl(
                    libc::PR_SET_SECCOMP,
                    libc::SECCOMP_MODE_FILTER,
                    std::ptr::addr_of!(filter),
                );
            }
        }
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use std::ffi::c_void;
    use windows_sys::Win32::System::Threading::{
        ProcessChildProcessPolicy, ProcessDynamicCodePolicy, ProcessExtensionPointDisablePolicy,
        ProcessImageLoadPolicy, SetProcessMitigationPolicy,
    };

    pub(super) fn apply() {
        // 每一项都是一个 32 位的开关组，1 是第一个开关：
        // 不启动子进程、不生成可执行内存、不加载外来的扩展点、不从网络加载模块
        for policy in [
            ProcessChildProcessPolicy,
            ProcessDynamicCodePolicy,
            ProcessExtensionPointDisablePolicy,
            ProcessImageLoadPolicy,
        ] {
            let flags: u32 = 1;
            // SAFETY: 缓冲区大小与这几种策略的结构一致
            unsafe {
                SetProcessMitigationPolicy(policy, std::ptr::from_ref(&flags).cast::<c_void>(), 4);
            }
        }
    }
}
