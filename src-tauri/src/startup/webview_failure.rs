//! WebView 子进程失败后的共同处理，与平台无关的部分都在这里：
//! - 按启动守护的规则决定重新加载、切兼容渲染还是退出，每个窗口各记各的；
//! - 只有主窗口会切兼容渲染或退出，桌面歌词等辅助窗口最多重新加载，不能连累整个应用；
//! - 重新加载的余量用完时记下这个窗口，用户再从托盘、启动器打开它时重新加载一次。
//!   以前这里只能留下空白窗口，二次启动又被单实例转给它，看起来就是「点了没反应」（#131）
//!
//! 订阅各平台的失败事件、在出事的 WebView 上直接重新加载，由 `webview_watch`（Windows）
//! 与 `webkit_watch`（Linux）负责。macOS 上 Tauri 默认在 WKWebView 内容进程退出时重新加载

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use tauri::{AppHandle, Manager, Runtime, WebviewWindow};

use super::guard::{self, WebviewFailure, WebviewHealth, WebviewReaction};
use super::main_window::LABEL as MAIN_LABEL;
use super::{failure_message, show_failure_dialog, FailureStage};

/// 每个窗口一份健康记录；窗口关掉再建时沿用，避免反复建窗绕过限速
static HEALTH: Mutex<BTreeMap<String, WebviewHealth>> = Mutex::new(BTreeMap::new());
/// 渲染进程没了、自动重新加载的余量也用完的窗口
static DEAD: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// 一次失败所处的情况：是否主窗口、主窗口界面是否就绪、能否切兼容渲染
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FailureContext {
    pub main: bool,
    pub ready: bool,
    /// 就绪后已经稳定用了一阵，见 [`guard::is_settled`]
    pub settled: bool,
    pub can_recover: bool,
}

impl FailureContext {
    /// 读当前的启动守护状态。辅助窗口都在主窗口就绪后才建，按已就绪处理，也从不切换渲染方式
    pub fn current(label: &str) -> Self {
        let main = label == MAIN_LABEL;
        Self {
            main,
            ready: !main || guard::is_ready(),
            settled: !main || guard::is_settled(),
            can_recover: main && guard::can_recover(),
        }
    }
}

/// 记下这次失败并决定怎么处理
pub fn react(label: &str, failure: WebviewFailure, context: FailureContext) -> WebviewReaction {
    react_at(label, failure, context, Instant::now())
}

fn react_at(
    label: &str,
    failure: WebviewFailure,
    context: FailureContext,
    now: Instant,
) -> WebviewReaction {
    // 界面刚出来浏览器进程就没了，或者刚为此重启过又没了：和起不来一样，重启同一套配置没有用
    let ready = context.ready && (context.settled || failure != WebviewFailure::BrowserExited);
    let reaction = {
        let mut health = HEALTH
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard::react_to_webview_failure(
            health.entry(label.to_string()).or_default(),
            failure,
            ready,
            context.can_recover,
            now,
        )
    };
    let reaction = if context.main {
        reaction
    } else {
        // 辅助窗口失败不能让整个应用退出或重启
        match reaction {
            WebviewReaction::Restart | WebviewReaction::Recover | WebviewReaction::GiveUp => {
                WebviewReaction::Ignore
            }
            other => other,
        }
    };
    let mut dead = DEAD.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    match (failure, reaction) {
        (_, WebviewReaction::Reload) => {
            dead.remove(label);
        }
        (WebviewFailure::RendererExited, WebviewReaction::Ignore) => {
            dead.insert(label.to_string());
        }
        _ => {}
    }
    reaction
}

/// 主窗口的页面没了（渲染进程退出）时先暂停原生播放。重新加载出来的页面从保存的状态恢复、显示为暂停；
/// 不暂停的话界面显示暂停而声音还在放，这首播完也不会接着放下一首：新页面认不出旧页面发起的播放请求。
///
/// 旧页面可能还有请求在打开远程音源，那时还没有在播放，单看 `is_playing` 会漏掉它：
/// 先推进播放代际，让这类请求在提交给引擎前被拒；已经起播、还没登记的会话由音频线程按代际静音
pub fn pause_if_page_lost(
    app: &AppHandle,
    label: &str,
    failure: WebviewFailure,
    reaction: WebviewReaction,
) {
    if !should_pause(label, failure, reaction) {
        return;
    }
    let app = app.clone();
    // 引擎锁可能要等一会儿，不能卡住 UI 线程
    tauri::async_runtime::spawn_blocking(move || {
        if let Some(state) = app.try_state::<crate::state::AppState>() {
            let generation = invalidate_page_requests(&state.playback_generation);
            let mut player = state.player.lock();
            if player.is_playing {
                player.pause();
                log::warn!(target: "webview", "paused playback because the main page was lost");
            }
            // 排在音频线程正在处理的播放命令之后：刚起播的旧会话也会被暂停
            player.silence_stale_sessions(generation);
        }
    });
}

/// 让旧页面发出、还没提交的播放请求失效，返回新的代际
///
/// 前端的请求代际从页面加载时的时间戳（微秒）起算，重新加载的页面发出的代际远大于这里，
/// 照常被接受
fn invalidate_page_requests(generation: &AtomicU64) -> u64 {
    generation.fetch_add(1, Ordering::AcqRel) + 1
}

fn should_pause(label: &str, failure: WebviewFailure, reaction: WebviewReaction) -> bool {
    label == MAIN_LABEL
        && failure == WebviewFailure::RendererExited
        && matches!(reaction, WebviewReaction::Reload | WebviewReaction::Ignore)
}

/// 这个窗口的页面是否因渲染进程退出而停在空白
pub fn is_dead(label: &str) -> bool {
    DEAD.lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .contains(label)
}

/// 用户重新打开窗口时调用：页面停在空白就重新加载一次。用户主动打开不受自动重载的限速约束
pub fn revive_if_dead<R: Runtime>(window: &WebviewWindow<R>) -> bool {
    let label = window.label();
    let was_dead = DEAD
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(label);
    if !was_dead {
        return false;
    }
    log::warn!(
        target: "webview",
        "`{label}` was left blank after its renderer exited, reloading it now that it is shown again",
    );
    if let Err(error) = window.reload() {
        log::warn!(target: "webview", "could not reload `{label}`: {error}");
        DEAD.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(label.to_string());
        return false;
    }
    true
}

/// 兼容渲染下界面也起不来：说明原因与日志位置后退出，不留一个永远空白的窗口
pub fn give_up(app: &AppHandle, detail: &str, ready: bool) {
    guard::record_failure(guard::FailureKind::WebviewProcessFailed, detail);
    let stage = if ready {
        FailureStage::Running
    } else {
        FailureStage::Startup
    };
    let message = failure_message(stage, detail, &crate::logging::log_dir());
    log::error!(target: "webview", "{message}");
    show_failure_dialog(message);
    if let Some(window) = app.get_webview_window(MAIN_LABEL) {
        let _ = window.hide();
    }
    app.exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn main_window(ready: bool) -> FailureContext {
        FailureContext {
            main: true,
            ready,
            settled: ready,
            can_recover: false,
        }
    }

    const AUXILIARY: FailureContext = FailureContext {
        main: false,
        ready: true,
        settled: true,
        can_recover: false,
    };

    #[test]
    fn a_renderer_that_keeps_crashing_is_marked_dead_until_it_reloads() {
        let label = "test-dead-main";
        let now = Instant::now();
        for _ in 0..3 {
            assert_eq!(
                react_at(
                    label,
                    WebviewFailure::RendererExited,
                    main_window(true),
                    now
                ),
                WebviewReaction::Reload
            );
            assert!(!is_dead(label));
        }
        assert_eq!(
            react_at(
                label,
                WebviewFailure::RendererExited,
                main_window(true),
                now
            ),
            WebviewReaction::Ignore
        );
        assert!(is_dead(label));
        // 其他种类的失败不会把已停在空白的窗口当成恢复了
        assert_eq!(
            react_at(label, WebviewFailure::GpuExited, main_window(true), now),
            WebviewReaction::Ignore
        );
        assert!(is_dead(label));
    }

    #[test]
    fn auxiliary_windows_never_take_the_whole_app_down() {
        let label = "test-auxiliary";
        let now = Instant::now();
        assert_eq!(
            react_at(label, WebviewFailure::BrowserExited, AUXILIARY, now),
            WebviewReaction::Ignore
        );
        let starting = FailureContext {
            main: false,
            ready: false,
            settled: false,
            can_recover: true,
        };
        assert_eq!(
            react_at(label, WebviewFailure::RendererExited, starting, now),
            WebviewReaction::Reload
        );
        assert_eq!(
            react_at(label, WebviewFailure::RendererExited, starting, now),
            WebviewReaction::Ignore
        );
    }

    #[test]
    fn the_main_window_still_gives_up_when_it_never_comes_up() {
        let label = "test-main-startup";
        let now = Instant::now();
        assert_eq!(
            react_at(
                label,
                WebviewFailure::RendererExited,
                main_window(false),
                now
            ),
            WebviewReaction::Reload
        );
        assert_eq!(
            react_at(
                label,
                WebviewFailure::RendererExited,
                main_window(false),
                now
            ),
            WebviewReaction::GiveUp
        );
    }

    #[test]
    fn a_lost_browser_process_restarts_only_an_app_that_was_running_fine() {
        let label = "test-main-browser";
        let now = Instant::now();
        let exited = WebviewFailure::BrowserExited;
        assert_eq!(
            react_at(label, exited, main_window(true), now),
            WebviewReaction::Restart
        );
        let just_up = FailureContext {
            settled: false,
            ..main_window(true)
        };
        assert_eq!(
            react_at(label, exited, just_up, now),
            WebviewReaction::GiveUp
        );
        let recoverable = FailureContext {
            can_recover: true,
            ..just_up
        };
        assert_eq!(
            react_at(label, exited, recoverable, now),
            WebviewReaction::Recover
        );
        // 渲染进程退出不受影响，照常重新加载
        assert_eq!(
            react_at(label, WebviewFailure::RendererExited, just_up, now),
            WebviewReaction::Reload
        );
    }

    #[test]
    fn only_a_lost_main_page_pauses_playback() {
        assert!(should_pause(
            MAIN_LABEL,
            WebviewFailure::RendererExited,
            WebviewReaction::Reload
        ));
        assert!(should_pause(
            MAIN_LABEL,
            WebviewFailure::RendererExited,
            WebviewReaction::Ignore
        ));
        // 退出或重启时不用管播放；GPU、无响应时页面还在
        assert!(!should_pause(
            MAIN_LABEL,
            WebviewFailure::RendererExited,
            WebviewReaction::GiveUp
        ));
        assert!(!should_pause(
            MAIN_LABEL,
            WebviewFailure::GpuExited,
            WebviewReaction::Ignore
        ));
        assert!(!should_pause(
            "desktop-lyrics",
            WebviewFailure::RendererExited,
            WebviewReaction::Reload
        ));
    }

    #[test]
    fn a_lost_page_invalidates_its_pending_requests_but_not_the_reloaded_pages() {
        // 旧页面在页面加载时刻的微秒时间戳上递增；正在打开音源的请求持有当前代际
        let loaded_at_us = 1_765_000_000_000_000u64;
        let pending = loaded_at_us + 3;
        let generation = AtomicU64::new(pending);
        let next = invalidate_page_requests(&generation);
        assert_ne!(
            generation.load(Ordering::Acquire),
            pending,
            "旧请求在提交前被拒"
        );
        assert_eq!(next, pending + 1);
        // 重新加载的页面在一秒后起算，它的第一个请求照常能登记（与 claim_generation 相同的判断）
        let reloaded = loaded_at_us + 1_000_000;
        assert!(generation.fetch_max(reloaded, Ordering::AcqRel) <= reloaded);
    }

    #[test]
    fn windows_keep_separate_budgets() {
        let now = Instant::now();
        for _ in 0..3 {
            react_at(
                "test-budget-a",
                WebviewFailure::RendererExited,
                AUXILIARY,
                now,
            );
        }
        assert_eq!(
            react_at(
                "test-budget-a",
                WebviewFailure::RendererExited,
                AUXILIARY,
                now
            ),
            WebviewReaction::Ignore
        );
        assert_eq!(
            react_at(
                "test-budget-b",
                WebviewFailure::RendererExited,
                AUXILIARY,
                now
            ),
            WebviewReaction::Reload
        );
    }
}
