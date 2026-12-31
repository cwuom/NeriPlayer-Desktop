#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! 组装根：插件、托管状态、启动步骤、命令注册与运行期事件都在各自模块里，这里只把它们按顺序接起来

use neri_player_desktop::auth;
use neri_player_desktop::commands::discover::recommend_cmd;
use neri_player_desktop::commands::{
    auth_cmd, neural_cmd, player_cmd, settings_cmd, sync_cmd, tray_cmd, update_cmd,
};
use neri_player_desktop::state::AppState;
use std::time::Duration;
use tauri::Manager;

/// 尽早限制 glibc arena 数与大分配阈值，让启动时的临时数据更容易在释放后归还系统。
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn tune_linux_allocator() {
    const SMALL_HEAP: i32 = 128 * 1024;
    const MAX_ARENAS: i32 = 4;
    unsafe {
        libc::mallopt(libc::M_TRIM_THRESHOLD, SMALL_HEAP);
        libc::mallopt(libc::M_MMAP_THRESHOLD, SMALL_HEAP);
        libc::mallopt(libc::M_ARENA_MAX, MAX_ARENAS);
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn tune_linux_allocator() {}

fn main() {
    tune_linux_allocator();
    // 被自己启动来运行模组的那个进程只做这一件事，应用的其余部分一概不初始化
    if std::env::args().nth(1).as_deref() == Some(neri_mod::SANDBOX_ARGUMENT) {
        neri_mod::run_sandbox();
        return;
    }
    // 改环境变量要在起任何线程之前
    neri_common::appimage::forget_foreign_environment();
    // 崩溃收集必须最早安装：之后任何线程 panic 都会把现场落盘
    neri_player_desktop::logging::install_panic_hook(env!("CARGO_PKG_VERSION"));
    // 主线程 panic（setup 失败等）会让进程直接退出，落盘后再弹出可见的说明
    neri_player_desktop::startup::install_fatal_error_dialog();
    // 访问违例这类原生崩溃不经过 panic 钩子，单独落盘
    neri_player_desktop::startup::native_crash::install(env!("CARGO_PKG_VERSION"));
    // 崩溃报告只读已收集好的系统信息，尽早在后台收一份
    neri_player_desktop::startup::system_info::prefetch();
    // 播放引擎的远程拉流与 Tauri 命令共用同一 tokio 运行时，reqwest 连接池不跨运行时
    neri_playback::runtime::install(tauri::async_runtime::handle().inner().clone());
    // WebView2 的渲染方式：默认交给 Chromium 按显卡与驱动决定。以前对所有机器强开 GPU 光栅化与
    // zero-copy，绕过了 Chromium 的驱动黑名单，部分显卡（反馈多为 AMD）上 GPU 进程起不来、界面
    // 出不来。上次启动失败、按住 Shift 或带 --safe-mode 时改用兼容渲染（关闭硬件加速）
    let launch = neri_player_desktop::startup::guard::begin(env!("CARGO_PKG_VERSION"));
    // 没有可用的 WebView2 运行时就问用户要不要现在装上；必须在建 Tauri 应用之前，
    // Tauri 建应用时就记下了运行时在不在
    let runtime_install_note = neri_player_desktop::startup::webview_runtime::ensure_installed();

    // Linux NVIDIA 私有驱动：在 GTK/WebKit 初始化前应用兼容设置，消除页面切换闪烁。
    // 默认关闭 DMA-BUF atlas 并改用定时 vblank（仍走 DMA-BUF 硬件合成，不强制 SHM）；
    // 仍闪烁时用 NERI_WEBKIT_FORCE_SHM=1 退到共享内存合成，完全跳过本兼容层用
    // NERI_DISABLE_NVIDIA_QUIRK=1。显式设置的环境变量始终优先。
    // Linux + NVIDIA proprietary: apply compatibility settings before GTK/WebKit init to
    // stop page-switch flicker. By default this disables the DMA-BUF atlas and switches to
    // the timer-based vblank (DMA-BUF hardware compositing stays on; SHM is not forced);
    // set NERI_WEBKIT_FORCE_SHM=1 to fall back to shared-memory compositing, or
    // NERI_DISABLE_NVIDIA_QUIRK=1 to skip this layer. Explicit env vars always win.
    // 兼容渲染要排在最前：它关掉的 DMA-BUF 渲染会影响后面几层的判断
    #[cfg(target_os = "linux")]
    neri_player_desktop::startup::software_rendering::apply(launch.mode);
    // 高刷新率要排在 NVIDIA 兼容层前面：它把 WEBKIT_FORCE_VBLANK_TIMER 设成 0，兼容层就不再强制 60Hz 定时器
    #[cfg(target_os = "linux")]
    neri_player_desktop::linux_high_refresh::apply();
    #[cfg(target_os = "linux")]
    neri_player_desktop::linux_graphics::apply_nvidia_webkit_workarounds();
    // WebKitGTK 2.54.x 的 Skia 合成器会让过渡与动态背景闪烁，与显卡无关，所有 Linux 都要在 WebView 启动前处理
    #[cfg(target_os = "linux")]
    neri_player_desktop::linux_webkit_compositor::apply_skia_compositor_workaround();

    // 在其余插件之前初始化统一日志：启动期直接读取持久化设置决定
    // 是否写文件与日志级别（此时尚无 app handle）
    let log_cfg = neri_player_desktop::logging::load_bootstrap_config();
    let launched_at_login = neri_player_desktop::startup::autostart::launched_at_login_now();
    let mut context = tauri::generate_context!();
    neri_player_desktop::startup::apply_graphics_mode(context.config_mut(), launch.mode);
    // 内嵌 WebView 的代理只能在建窗口时定下，按启动时保存的自定义代理写进窗口配置
    neri_player_desktop::webview_args::apply_network_proxy(
        context.config_mut(),
        neri_player_desktop::webview_args::bootstrap_proxy_endpoint().as_ref(),
    );

    // 单实例保护必须最先注册：双实例会共享 deviceId 与 causal counter，
    // 重复发号 token 造成跨设备同步静默数据损坏，playlists/stats 等
    // 落盘文件也会互相覆盖。二次启动改为聚焦已有窗口
    let single_instance = neri_player_desktop::startup::single_instance_supported();
    let mut builder = tauri::Builder::default().register_asynchronous_uri_scheme_protocol(
        neri_player_desktop::commands::image_cmd::server_cover::SCHEME,
        neri_player_desktop::commands::image_cmd::server_cover::serve,
    );
    builder = builder.register_asynchronous_uri_scheme_protocol(
        neri_player_desktop::mods::pictures::SCHEME,
        neri_player_desktop::mods::pictures::serve,
    );
    if single_instance {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            // 已经在运行时系统登录又拉起一次（macOS 登录时恢复上次打开的应用），不去打扰
            if neri_player_desktop::startup::autostart::launched_at_login(&args) {
                return;
            }
            // 主窗口可能还没建好、这里显示不了：先记下，开机自启就不再留在托盘
            neri_player_desktop::startup::autostart::request_window();
            // 安装包的冒烟测试（scripts/smoke/launch-app.mjs）按这句判断有没有交给已有的实例
            log::info!(target: "startup", "opened again, showing the window");
            tray_cmd::show_main_window(app);
        }));
    }
    // Windows 的单实例保护用系统互斥量，不会同时放行两个
    if cfg!(not(windows)) {
        builder = builder.plugin(neri_player_desktop::startup::instance_lock_plugin());
    }
    builder
        .plugin(neri_player_desktop::logging::build_plugin(
            log_cfg.log_to_file,
            log_cfg.level,
        ))
        .plugin(tauri_plugin_opener::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state == tauri_plugin_global_shortcut::ShortcutState::Pressed {
                        tray_cmd::lightweight::shortcut_pressed(app, shortcut);
                    }
                })
                .build(),
        )
        .plugin(tauri_plugin_store::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .manage(AppState::new())
        .manage(neri_player_desktop::lan::LanService::default())
        .manage(update_cmd::UpdaterState::default())
        .manage(neural_cmd::NeuralState::default())
        .manage(recommend_cmd::BiliDetailLoads::default())
        .setup(move |app| {
            let handle = app.handle().clone();
            // 日志插件初始化时把 max_level 放到了 Trace，这里收回到设置的级别
            neri_player_desktop::logging::set_runtime_level(log_cfg.level);
            neri_player_desktop::startup::log_launch(&launch);
            if !single_instance {
                log::warn!(target: "startup", "the session bus address is unusable, running without single-instance protection");
            }
            if let Some(note) = &runtime_install_note {
                log::info!(target: "webview", "{note}");
            }
            #[cfg(target_os = "macos")]
            tray_cmd::quit::macos::install(&handle);
            let files_match = update_cmd::recover_interrupted_update();
            neri_player_desktop::startup::autostart::refresh_moved_entry(&handle);
            // 安装包把 FFmpeg 和推理运行库放在资源目录的 ffmpeg/、neural/ 下，各平台、各包格式的位置由 Tauri 给出。
            // 排在建窗口之前：页面一打开就可能查询解码能力，那时会触发加载
            match app.path().resource_dir() {
                // 几个动态库可能一半新一半旧，加载了会崩；没有它们只是少数格式放不了、卡拉 OK 用不了，下次启动会再还原
                _ if !files_match => {
                    log::error!(
                        target: "audio-decoder",
                        "the last update could not be rolled back, not loading the bundled libraries",
                    );
                    neri_playback::ffmpeg::disable_bundled();
                    neri_neural::runtime::disable_bundled();
                }
                Ok(resources) => {
                    neri_playback::ffmpeg::set_bundled_directory(resources.join("ffmpeg"));
                    neri_neural::runtime::set_bundled_directory(resources.join("neural"));
                }
                Err(error) => log::warn!(
                    target: "audio-decoder",
                    "resource directory unavailable, looking for FFmpeg next to the executable only: {error}",
                ),
            }
            // 页面一打开就会来问有哪些模组
            neri_player_desktop::mods::start(&handle);
            // 主窗口在这里建（配置里 create: false）：WebView2 建不起来时先自救，不让 Tauri 直接 panic。
            // 下面用到主窗口的都要排在它后面
            neri_player_desktop::startup::main_window::create(app);

            #[cfg(target_os = "linux")]
            if let Some(quirk) = neri_player_desktop::linux_graphics::apply_nvidia_webkit_workarounds() {
                log::info!(
                    target: "linux-graphics",
                    "NVIDIA WebKitGTK workaround active: explicit_sync_disabled={}, frames_allowed={:?}, vsync_disabled={}, dmabuf_atlas_disabled={}, vblank_timer_forced={}, dmabuf_shm_forced={}, dmabuf_disabled={}, software_compositing={}, dmabuf_renderer_forced={}",
                    quirk.explicit_sync_disabled, quirk.frames_allowed, quirk.vsync_disabled,
                    quirk.dmabuf_atlas_disabled, quirk.vblank_timer_forced, quirk.dmabuf_shm_forced,
                    quirk.dmabuf_disabled, quirk.software_compositing, quirk.dmabuf_renderer_forced,
                );
            }
            #[cfg(target_os = "linux")]
            {
                let (version, decision) =
                    neri_player_desktop::linux_webkit_compositor::apply_skia_compositor_workaround();
                log::info!(target: "linux-graphics", "WebKitGTK {version:?}: skia compositor {decision:?}");
            }

            // 后台预加载 FFmpeg：第一首杜比或 Opus 曲目起播时就不用再等动态库加载
            let preload = std::thread::Builder::new()
                .name("ffmpeg-preload".into())
                .spawn(|| {
                    let _ = neri_playback::ffmpeg::runtime();
                });
            if let Err(error) = preload {
                log::warn!(target: "audio-decoder", "could not start FFmpeg preloading: {error}");
            }
            // 上次应用内更新让位出来的旧文件，旧进程退出后才删得掉
            if let Err(error) = std::thread::Builder::new()
                .name("update-cleanup".into())
                .spawn(update_cmd::cleanup_after_update)
            {
                log::warn!(target: "update", "could not start update cleanup: {error}");
            }

            // 系统托盘：关闭主窗口后收进托盘继续播放。托盘建不出来（资源管理器没起来、精简版系统、Linux 上打不开 AppIndicator 库）
            // 不该让整个应用打不开，没有托盘时关闭主窗口改为直接退出
            if let Err(error) = tray_cmd::setup(app) {
                log::error!(target: "tray", "system tray unavailable, continuing without it: {error}");
            }
            // 开机自启拉起并选了留在托盘时不弹出主窗口，也不用兜底显示：页面卡住时从托盘打开一样看得到
            if !neri_player_desktop::startup::autostart::decide_start_in_tray(&handle, launched_at_login) {
                neri_player_desktop::startup::reveal_main_window_when_stuck(&handle);
            }

            // 本地音乐库：读索引、开始监视文件夹，后台做一次增量校对
            neri_library::library::local_index::start(neri_player_desktop::events::event_sink(&handle));

            // 恢复持久化的登录 Cookie
            {
                let state = handle.state::<AppState>();
                let saved_auth = auth::cookies::load_auth(&handle);
                neri_platform::auth::cookie_jar::inject_all(&state.cookie_jar, &saved_auth);
                *state.auth.lock() = saved_auth;
            }

            // 代理模式与 YouTube 地区偏好在首批请求前就按已保存的设置生效，不等前端水合
            match neri_player_desktop::settings::store::load_settings(&handle) {
                Ok(loaded) => {
                    let route = settings_cmd::network_route(&loaded.settings);
                    let state = handle.state::<AppState>();
                    if route != state.network_route() {
                        state.apply_network_route(route);
                    }
                    settings_cmd::apply_runtime_settings(&handle, &loaded.settings);
                    neri_player_desktop::startup::asset_scope::allow_configured_folders(&handle, loaded.settings.download_dir.clone());
                    let handle_prune = handle.clone();
                    let cache_limit = loaded.settings.max_cache_size;
                    tauri::async_runtime::spawn_blocking(move || {
                        player_cmd::prune_media_caches(&handle_prune, cache_limit);
                    });
                }
                Err(error) => log::warn!(target: "settings", "启动时读取设置失败: {error}"),
            }

            // 启动即主动保鲜一次 YouTube 会话, 让长期空闲的登录在首次使用前完成 cookie 轮换
            {
                let handle_yt = handle.clone();
                tauri::async_runtime::spawn(async move {
                    let state = handle_yt.state::<AppState>();
                    auth_cmd::maybe_refresh_youtube_session(&handle_yt, state.inner(), true).await;
                    // 会话保鲜之后再预热：首页请求和令牌页面都要用轮换后的 Cookie
                    let auth = state.auth.lock().youtube.clone();
                    neri_platform::api::youtube::playback::warm_playback(auth.clone(), || state.bypasses_system_proxy()).await;
                    // 令牌绑首页配置里的身份，等首页配置拿到后再起隐藏页面铸造
                    neri_platform::api::youtube::playback::warm_po_token_session(
                        auth.as_ref(),
                        &neri_player_desktop::platform_webview::youtube_host(&handle_yt),
                    );
                });
            }

            // 进程长时间保持运行时也要定期触发 SIDTS 主动轮换, 不能只依赖启动或下一次页面访问
            {
                let handle_yt = handle.clone();
                tauri::async_runtime::spawn(async move {
                    let mut interval = tokio::time::interval(Duration::from_secs(300));
                    interval.tick().await;
                    loop {
                        interval.tick().await;
                        let state = handle_yt.state::<AppState>();
                        auth_cmd::maybe_refresh_youtube_session(&handle_yt, state.inner(), false)
                            .await;
                    }
                });
            }

            // 启动时迁移同步 Token 和 WebDAV 密码到当前构建的凭据存储
            sync_cmd::initialize_secure_storage(&handle);

            // 系统媒体会话 (SMTC / MPRIS) 与每 200ms 的播放心跳；要排在主窗口创建之后
            neri_player_desktop::playback_ticker::start(app)?;

            Ok(())
        })
        .invoke_handler(neri_player_desktop::ipc_registry::invoke_handler())
        .build(context)
        // 单实例检查在 build() 里，二次启动已经在那里退出：走到这里的是唯一的实例，从现在起记作一次启动
        .inspect(|_| neri_player_desktop::startup::guard::mark_primary_instance())
        .unwrap_or_else(|error| neri_player_desktop::startup::exit_on_startup_failure(error))
        .run(neri_player_desktop::app_lifecycle::handle_run_event);
}
