#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use neri_playback::analyzer::SharedAudioLevel;
use neri_playback::media_session::{MediaAction, MediaSessionController};
use neri_player_desktop::auth;
use neri_player_desktop::commands::discover::{
    comment_cmd, explore_cmd, recommend_cmd, search_cmd,
};
use neri_player_desktop::commands::{
    auth_cmd, cache_cmd, debug_cmd, desktop_lyrics_cmd, download_cmd, image_cmd, lan_cmd,
    library_cmd, listen_together_cmd, local_files_cmd, lyrics_cmd, mouse_cmd, play_history_cmd,
    playback_fallback_cmd, player_cmd, settings_cmd, stats_cmd, storage_cmd, sync_cmd, tray_cmd,
    update_cmd, user_data_cmd,
};
use neri_player_desktop::state::AppState;
use std::sync::mpsc;
use std::time::Duration;
use tauri::{Emitter, Manager, WindowEvent};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlaybackFinishState {
    None,
    Ended,
    Stalled,
}

fn classify_playback_finish(
    finished_flag: bool,
    was_playing: bool,
    position_ms: u64,
    duration_ms: u64,
    queried_generation: Option<u64>,
    loaded_generation: Option<u64>,
) -> PlaybackFinishState {
    if queried_generation.is_none()
        || queried_generation != loaded_generation
        || !finished_flag
        || !was_playing
        || position_ms <= 500
    {
        return PlaybackFinishState::None;
    }

    // 流式内容可能没有 Content-Length，duration 为 0 时 EOF 就是正常结束。
    // 只有已知时长且明显不在结尾才作为中段断流恢复
    if duration_ms == 0
        || position_ms.saturating_add(5_000) >= duration_ms
        || position_ms.saturating_mul(100) / duration_ms >= 98
    {
        PlaybackFinishState::Ended
    } else {
        PlaybackFinishState::Stalled
    }
}

fn main() {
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

    tauri::Builder::default()
        // 单实例保护必须最先注册：双实例会共享 deviceId 与 causal counter，
        // 重复发号 token 造成跨设备同步静默数据损坏，playlists/stats 等
        // 落盘文件也会互相覆盖。二次启动改为聚焦已有窗口
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            // 已经在运行时系统登录又拉起一次（macOS 登录时恢复上次打开的应用），不去打扰
            if neri_player_desktop::startup::autostart::launched_at_login(&args) {
                return;
            }
            // 主窗口可能还没建好、这里显示不了：先记下，开机自启就不再留在托盘
            neri_player_desktop::startup::autostart::request_window();
            tray_cmd::show_main_window(app);
        }))
        .plugin(neri_player_desktop::logging::build_plugin(
            log_cfg.log_to_file,
            log_cfg.level,
        ))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_store::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .manage(AppState::new())
        .manage(neri_player_desktop::lan::LanService::default())
        .manage(update_cmd::UpdaterState::default())
        .manage(recommend_cmd::BiliDetailLoads::default())
        .setup(move |app| {
            let handle = app.handle().clone();
            // 日志插件初始化时把 max_level 放到了 Trace，这里收回到设置的级别
            neri_player_desktop::logging::set_runtime_level(log_cfg.level);
            neri_player_desktop::startup::log_launch(&launch);
            if let Some(note) = &runtime_install_note {
                log::info!(target: "webview", "{note}");
            }
            // 主窗口在这里建（配置里 create: false）：WebView2 建不起来时先自救，不让 Tauri 直接 panic。
            // 下面用到主窗口的都要排在它后面
            neri_player_desktop::startup::main_window::create(app);
            #[cfg(windows)]
            if let Some(win) = app.get_webview_window("main") {
                neri_player_desktop::startup::webview_watch::install(&handle, &win);
            }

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

            // 安装包把 FFmpeg 放在资源目录的 ffmpeg/ 下，各平台、各包格式的位置由 Tauri 给出
            match app.path().resource_dir() {
                Ok(resources) => {
                    neri_playback::ffmpeg::set_bundled_directory(resources.join("ffmpeg"));
                }
                Err(error) => log::warn!(
                    target: "audio-decoder",
                    "resource directory unavailable, looking for FFmpeg next to the executable only: {error}",
                ),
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

            // macOS 使用原生红绿灯（Overlay 标题栏）；Windows/Linux 移除原生装饰，
            // 由前端 TitleBar.vue 自绘窗口控制。配置里 decorations 默认为 true 以
            // 启用 macOS 的 titleBarStyle Overlay，其余平台在此运行时关闭。
            #[cfg(not(target_os = "macos"))]
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.set_decorations(false);
            }

            #[cfg(windows)]
            if let Some(win) = app.get_webview_window("main") {
                pause_rendering_while_minimized(win);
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
            if let Some(win) = app.get_webview_window("main") {
                neri_player_desktop::taskbar_thumbbar::install(&handle, &win);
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
                    settings_cmd::apply_runtime_settings(&loaded.settings);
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

            // 初始化系统媒体会话 (SMTC / MPRIS)
            let (media_action_tx, media_action_rx) = mpsc::channel::<MediaAction>();

            // 获取 HWND（Windows 必需）
            let hwnd: Option<*mut std::ffi::c_void> = {
                #[cfg(target_os = "windows")]
                {
                    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
                    let result = app.get_webview_window("main").and_then(|w| {
                        let handle = w.window_handle().ok()?;
                        if let RawWindowHandle::Win32(h) = handle.as_raw() {
                            Some(h.hwnd.get() as *mut std::ffi::c_void)
                        } else {
                            None
                        }
                    });
                    result
                }
                #[cfg(not(target_os = "windows"))]
                {
                    None
                }
            };

            let media_session = MediaSessionController::new(hwnd, media_action_tx);
            if media_session.is_none() {
                log::warn!(target: "media_session", "系统媒体会话不可用（非致命）");
            }

            // 后台定时器：每 200ms 推送播放位置 + 媒体会话同步
            let handle_ticker = handle.clone();
            std::thread::spawn(move || {
                let mut last_stalled = None;
                let mut media_update_counter: u32 = 0;
                // 缓存上次发送给 media session 的元数据 ID，避免重复设置
                let mut last_media_track_id = String::new();
                // 每 300 tick（约 60s）回收一次服务端轮换的 Cookie
                let mut cookie_sync_counter: u32 = 0;
                let mut last_output_format = None;

                loop {
                    std::thread::sleep(Duration::from_millis(200));

                    let state = handle_ticker.state::<AppState>();

                    cookie_sync_counter = cookie_sync_counter.wrapping_add(1);
                    if cookie_sync_counter.is_multiple_of(300) {
                        auth_cmd::persist_rotated_cookies(&handle_ticker, state.inner());
                    }

                    // 处理媒体键事件
                    while let Ok(action) = media_action_rx.try_recv() {
                        match action {
                            MediaAction::Play => {
                                let _ = handle_ticker.emit("media:play", ());
                            }
                            MediaAction::Pause => {
                                let _ = handle_ticker.emit("media:pause", ());
                            }
                            MediaAction::Toggle => {
                                let _ = handle_ticker.emit("media:toggle", ());
                            }
                            MediaAction::Next => {
                                let _ = handle_ticker.emit("media:next", ());
                            }
                            MediaAction::Previous => {
                                let _ = handle_ticker.emit("media:previous", ());
                            }
                            MediaAction::SeekTo(ms) => {
                                let _ = handle_ticker.emit(
                                    "media:seek-requested",
                                    serde_json::json!({ "positionMs": ms }),
                                );
                            }
                        }
                    }

                    // 快速快照（锁持有 <1μs）
                    let (snapshot, output_removed_generation, lost_session_generation) = {
                        let mut player = state.player.lock();
                        // 先对齐拔出耳机导致的暂停，下面的快照才是暂停态
                        let output_removed_generation = player
                            .take_output_removed_pause()
                            .then(|| player.loaded_generation().unwrap_or(0));
                        let lost_session_generation = player.take_lost_output_session();
                        let snapshot = player.current_path.is_some().then(|| {
                            (
                                player.is_playing,
                                player.position_ms(),
                                player.duration_ms,
                                player.loaded_generation().unwrap_or(0),
                                player.ended_transition(),
                                player.shared_audio_level.clone(),
                            )
                        });
                        (snapshot, output_removed_generation, lost_session_generation)
                    }; // <- 锁在此释放

                    if let Some(request_generation) = output_removed_generation {
                        let _ = handle_ticker.emit(
                            "player:output-device-removed",
                            serde_json::json!({ "requestGeneration": request_generation }),
                        );
                    }
                    // 暂停态下输出会话重建失败被丢弃：让前端下次继续时重新装载
                    if let Some(request_generation) = lost_session_generation {
                        let _ = handle_ticker.emit(
                            "player:output-session-lost",
                            serde_json::json!({ "requestGeneration": request_generation }),
                        );
                    }
                    // 换歌、拔出设备、系统默认设备变化都会重建输出流，设置页据此刷新独占状态
                    let output_format = neri_playback::player::active_output_format();
                    if output_format != last_output_format {
                        let _ = handle_ticker.emit("player:output-format", &output_format);
                        last_output_format = output_format;
                    }

                    // 托盘更新会等主线程执行，必须在 player 锁外调用
                    tray_cmd::sync_playing(
                        &handle_ticker,
                        snapshot.as_ref().is_some_and(|snapshot| snapshot.0),
                    );

                    let Some((snap_playing, snap_pos, snap_dur, snap_generation, ended_transition, shared_level)) =
                        snapshot
                    else {
                        last_stalled = None;
                        // 空闲时也更新 media session 状态
                        if !last_media_track_id.is_empty() {
                            if let Some(ref ms) = media_session {
                                ms.stop();
                            }
                            last_media_track_id.clear();
                        }
                        continue;
                    };

                    // 发射事件（无锁）
                    if snap_playing || snap_pos > 0 {
                        let _ = handle_ticker.emit(
                            "player:position",
                            serde_json::json!({
                                "positionMs": snap_pos,
                                "durationMs": snap_dur,
                                "isPlaying": snap_playing,
                                "requestGeneration": snap_generation,
                                // 曲终事件只发一次，位置快照可让主页面在漏收后补处理
                                "endedTransition": ended_transition,
                            }),
                        );
                    }

                    if snap_playing {
                        if let Some((level, beat)) = SharedAudioLevel::try_snapshot(&shared_level) {
                            let _ = handle_ticker.emit(
                                "player:audio-level",
                                serde_json::json!({
                                    "level": level,
                                    "beat": beat,
                                }),
                            );
                        }
                    }

                    // 媒体会话同步（每 1s = 每 5 个 tick）
                    if let Some(ref ms) = media_session {
                        media_update_counter += 1;

                        // 元数据来源改为前端镜像: PlayQueue 从不被前端填充, 读它使
                        // SMTC/MPRIS 永远拿不到曲目信息（PB-01）
                        let current_meta = state.media_metadata.lock().clone();
                        if let Some(meta) = current_meta {
                            if !meta.id.is_empty() && meta.id != last_media_track_id {
                                last_media_track_id = meta.id.clone();
                                ms.update_metadata(
                                    &meta.title,
                                    &meta.artist,
                                    &meta.album,
                                    meta.cover_url.as_deref(),
                                    meta.duration_ms,
                                );
                            }
                        }

                        if media_update_counter >= 5 {
                            media_update_counter = 0;
                            ms.update_playback(snap_playing, snap_pos);
                        }
                    }

                    // 慢检测：短锁发起查询，锁外等待结果——旧实现在持锁状态下
                    // recv_timeout(100ms)，音频线程忙（crossfade/prepare/seek）时
                    // 每 tick 持锁满 100ms，阻塞 pause/get_player_state 等命令
                    // 中段解码饿死/虚拟 body 落点失败不能当「播完」——只在接近曲尾才 emit track-ended
                    {
                        let (
                            finished_rx, position_ms, duration_ms, queried_generation, queried_transition,
                        ) = {
                            let player = state.player.lock();
                            (
                                player.begin_finished_query(),
                                player.position_ms(),
                                player.duration_ms,
                                player.loaded_generation(),
                                player.transition_generation(),
                            )
                        }; // <- 锁在此释放，下面的等待不再挡住其他 player 命令
                        let finished_flag = finished_rx
                            .map(|rx| {
                                rx.recv_timeout(Duration::from_millis(100)).unwrap_or(false)
                            })
                            .unwrap_or(false);
                        let finish_state = {
                            let mut player = state.player.lock();
                            let finish_state = classify_playback_finish(
                                finished_flag,
                                player.is_playing
                                    && player.transition_generation() == queried_transition,
                                position_ms,
                                duration_ms,
                                queried_generation,
                                player.loaded_generation(),
                            );
                            // 等待期间可能已经加载新歌，校验与结束标记必须共用这次锁
                            if finish_state == PlaybackFinishState::Ended {
                                player.mark_ended(queried_transition);
                            }
                            finish_state
                        };
                        let finished = finish_state == PlaybackFinishState::Ended;
                        // 曲中断流/解码饿死/DeviceLost 重建失败不能当播完静默卡死，
                        // 发独立 stalled 事件让前端从当前位置重试
                        let stalled = (finish_state == PlaybackFinishState::Stalled)
                            .then_some((queried_generation, queried_transition));
                        if stalled.is_some() && stalled != last_stalled {
                            if let Some(generation) = queried_generation {
                                handle_ticker
                                    .state::<neri_player_desktop::lan::LanService>()
                                    .playback_stalled(generation);
                            }
                            let _ = handle_ticker.emit(
                                "player:playback-stalled",
                                serde_json::json!({
                                    "positionMs": position_ms,
                                    "requestGeneration": queried_generation.unwrap_or(0),
                                    // 直链被远端拒绝时前端要把它交回解析端，而不只是原样重新解析
                                    "forbidden": queried_generation.is_some_and(
                                        neri_playback::remote::forbidden_in_generation,
                                    ),
                                }),
                            );
                        }
                        last_stalled = stalled;
                        if finished {
                            if let Some(generation) = queried_generation {
                                handle_ticker
                                    .state::<neri_player_desktop::lan::LanService>()
                                    .track_ended(generation);
                            }
                            let _ = handle_ticker.emit(
                                "player:track-ended",
                                serde_json::json!({
                                    "requestGeneration": queried_generation.unwrap_or(0),
                                    "endedTransition": queried_transition,
                                    "positionMs": position_ms,
                                    "durationMs": duration_ms,
                                }),
                            );
                        }
                    }
                }
            });

            Ok(())
        })
        .invoke_handler({
            // 安全护栏：Tauri 无条件向每个 webview（含加载第三方远端页面的登录窗口）注入
            // IPC 脚本，且应用自定义命令不经 ACL 校验。仅放行主窗口调用命令，阻止登录页
            // （music.163.com / passport.bilibili.com / accounts.google.com）上的任意 JS
            // 越权调用 save_file_bytes 等命令写/读任意文件或导出凭据
            // 桌面歌词窗口只允许读取显示快照，播放和账号命令仍只对主窗口开放
            let app_handler: Box<
                dyn Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static,
            > = Box::new(tauri::generate_handler![
            desktop_lyrics_cmd::open_desktop_lyrics,
            desktop_lyrics_cmd::close_desktop_lyrics,
            desktop_lyrics_cmd::publish_desktop_lyrics,
            desktop_lyrics_cmd::get_desktop_lyrics_snapshot,
            desktop_lyrics_cmd::set_desktop_lyrics_lock,
            desktop_lyrics_cmd::desktop_lyrics_hit_region,
            desktop_lyrics_cmd::desktop_lyrics_action,
            player_cmd::trace_playback_ui,
            player_cmd::begin_playback_request,
            player_cmd::play_file,
            player_cmd::play_cached_audio,
            player_cmd::play_cached_audio_candidates,
            player_cmd::has_cached_audio,
            player_cmd::play_url,
            player_cmd::play_url_fast,
            player_cmd::play_url_streaming,
            player_cmd::prewarm_remote_audio,
            player_cmd::pause,
            player_cmd::resume,
            player_cmd::toggle_play_pause,
            player_cmd::confirm_output_removed_pause,
            player_cmd::set_volume,
            player_cmd::list_audio_output_devices,
            player_cmd::set_audio_output_device,
            player_cmd::set_audio_exclusive_mode,
            player_cmd::seek,
            player_cmd::stop,
            player_cmd::set_speed,
            player_cmd::set_pitch,
            player_cmd::set_vinyl_effect,
            player_cmd::set_audio_effects,
            player_cmd::get_audio_effects_stats,
            player_cmd::set_loudness_gain,
            player_cmd::set_normalize_volume,
            player_cmd::set_volume_balance,
            player_cmd::set_equalizer,
            player_cmd::reset_audio_effects,
            player_cmd::pause_with_fade,
            player_cmd::resume_with_fade,
            player_cmd::crossfade_url,
            player_cmd::crossfade_url_fast,
            player_cmd::crossfade_url_streaming,
            player_cmd::crossfade_file,
            player_cmd::get_player_state,
            player_cmd::update_media_metadata,
            player_cmd::next_track,
            player_cmd::prev_track,
            player_cmd::set_queue,
            player_cmd::toggle_shuffle,
            player_cmd::cycle_repeat,
            library_cmd::scan_music_directory,
            local_files_cmd::scan_local_files,
            local_files_cmd::cancel_local_scan,
            local_files_cmd::get_local_playlist_tracks,
            local_files_cmd::local_library_snapshot,
            local_files_cmd::local_library_add_folder,
            local_files_cmd::local_library_remove_folder,
            local_files_cmd::local_library_rescan,
            local_files_cmd::local_library_cancel_scan,
            local_files_cmd::edit_local_file_tags,
            local_files_cmd::get_local_audio_info,
            player_cmd::release_audio_file,
            player_cmd::get_playback_audio_info,
            player_cmd::get_audio_output_format,
            player_cmd::get_decoder_capabilities,
            player_cmd::set_multichannel_drc,
            library_cmd::list_playlists,
            library_cmd::get_playlist_usage_stats,
            library_cmd::record_playlist_open,
            library_cmd::get_home_local_playlists,
            library_cmd::create_playlist,
            library_cmd::ensure_favorites_playlist,
            library_cmd::delete_playlist,
            library_cmd::rename_playlist,
            library_cmd::get_playlist_tracks,
            library_cmd::add_to_playlist,
            library_cmd::add_tracks_to_playlist,
            library_cmd::remove_from_playlist,
            library_cmd::remove_tracks_from_playlist,
            library_cmd::reorder_playlist_tracks,
            library_cmd::reorder_playlists,
            library_cmd::update_playlist_track,
            library_cmd::record_lyric_override,
            library_cmd::list_favorite_playlists,
            library_cmd::set_artist_favorite,
            library_cmd::set_playlist_favorite,
            library_cmd::refresh_playlist_favorite,
            library_cmd::is_playlist_favorite,
            library_cmd::import_followed_artists,
            library_cmd::get_bili_artist_detail,
            library_cmd::get_bili_artist_contents,
            library_cmd::get_bili_artist_collection,
            library_cmd::get_youtube_artist_detail,
            library_cmd::get_youtube_artist_items,
            playback_fallback_cmd::find_netease_local_sources,
            playback_fallback_cmd::find_netease_bili_sources,
            search_cmd::search,
            explore_cmd::explore_search,
            explore_cmd::resolve_share_link,
            explore_cmd::get_bili_video_info,
            explore_cmd::resolve_youtube_creators,
            explore_cmd::resolve_bili_uploader,
            comment_cmd::get_comments,
            comment_cmd::get_comment_replies,
            comment_cmd::send_comment,
            comment_cmd::set_comment_liked,
            image_cmd::fetch_bilibili_cover,
            lyrics_cmd::parse_lrc_content,
            lyrics_cmd::load_lyrics_file,
            lyrics_cmd::fetch_lyrics,
            lyrics_cmd::get_bili_subtitle_tracks,
            lyrics_cmd::get_bili_subtitle_payload,
            lyrics_cmd::load_local_lyrics,
            lyrics_cmd::fetch_word_timed_lyrics,
            lyrics_cmd::fetch_qq_song_lyrics,
            lyrics_cmd::fetch_netease_romanized_lyric,
            lyrics_cmd::match_lyrics,
            settings_cmd::get_settings,
            settings_cmd::ui_scale_supported,
            settings_cmd::align_traffic_lights,
            settings_cmd::save_settings,
            settings_cmd::get_app_data_dir,
            settings_cmd::import_background_image,
            settings_cmd::clear_background_images,
            settings_cmd::get_log_dir,
            settings_cmd::get_netease_song_url,
            settings_cmd::get_qq_song_url,
            settings_cmd::get_bili_audio_url,
            settings_cmd::get_youtube_audio_url,
            settings_cmd::save_file_bytes,
            settings_cmd::set_bypass_proxy,
            settings_cmd::set_network_endpoints,
            settings_cmd::get_build_info,
            settings_cmd::get_linux_graphics_compat,
            settings_cmd::claim_linux_first_run_notice,
            settings_cmd::startup_ready,
            settings_cmd::startup_stays_in_tray,
            settings_cmd::get_autostart_status,
            settings_cmd::set_autostart_enabled,
            settings_cmd::get_graphics_status,
            settings_cmd::set_graphics_mode,
            settings_cmd::take_graphics_notice,
            settings_cmd::get_high_refresh_status,
            settings_cmd::set_high_refresh_enabled,
            settings_cmd::get_system_accent_color,
            settings_cmd::probe_platform_connectivity,
            debug_cmd::get_recent_logs,
            debug_cmd::audio_engine_stats,
            debug_cmd::export_debug_report,
            debug_cmd::reveal_in_file_manager,
            debug_cmd::list_crash_reports,
            debug_cmd::read_crash_report,
            debug_cmd::clear_crash_reports,
            debug_cmd::debug_trigger_crash,
            storage_cmd::get_storage_usage,
            storage_cmd::clear_storage_cache,
            storage_cmd::get_media_cache_dir,
            storage_cmd::set_media_cache_dir,
            storage_cmd::reset_media_cache_dir,
            storage_cmd::open_media_cache_dir,
            auth_cmd::login_netease,
            auth_cmd::login_bilibili,
            auth_cmd::login_youtube,
            auth_cmd::login_with_cookies,
            auth_cmd::refresh_youtube_profile,
            auth_cmd::get_youtube_session_status,
            auth_cmd::check_auth_status,
            auth_cmd::get_debug_cookie_storage_status,
            auth_cmd::clear_debug_cookie_storage,
            auth_cmd::logout,
            recommend_cmd::get_recommended_playlists,
            recommend_cmd::get_recommended_songs,
            recommend_cmd::get_netease_home_section,
            recommend_cmd::get_netease_heartbeat_songs,
            recommend_cmd::get_user_playlists,
            recommend_cmd::get_user_account,
            recommend_cmd::get_home_feed,
            recommend_cmd::get_high_quality_playlists,
            recommend_cmd::get_high_quality_tags,
            recommend_cmd::like_song,
            recommend_cmd::get_netease_sync_playlists,
            recommend_cmd::prepare_netease_sync_plan,
            recommend_cmd::sync_to_netease_playlist,
            recommend_cmd::get_liked_song_ids,
            recommend_cmd::get_album_detail,
            recommend_cmd::get_netease_artist_detail,
            recommend_cmd::get_netease_artist_albums,
            recommend_cmd::get_netease_artist_songs,
            recommend_cmd::get_netease_song_detail,
            recommend_cmd::get_netease_song_encyclopedia,
            recommend_cmd::get_user_stared_albums,
            recommend_cmd::get_netease_cloud_page,
            recommend_cmd::get_bili_fav_folder_info,
            recommend_cmd::get_bili_favorite_items,
            recommend_cmd::get_bili_favorite_folder,
            recommend_cmd::cancel_bili_detail_load,
            recommend_cmd::get_bili_account_mid,
            recommend_cmd::get_bili_watch_later,
            recommend_cmd::get_bili_music_rank,
            recommend_cmd::get_bili_music_hot,
            recommend_cmd::validate_auth,
            recommend_cmd::get_netease_playlist_detail,
            recommend_cmd::get_youtube_playlist_detail,
            sync_cmd::get_github_sync_config,
            sync_cmd::get_sync_preferences,
            sync_cmd::validate_github_token,
            sync_cmd::create_github_repo,
            sync_cmd::use_existing_github_repo,
            sync_cmd::configure_github_sync,
            sync_cmd::sync_github,
            sync_cmd::approve_sync_protocol_upgrade,
            sync_cmd::disconnect_github_sync,
            sync_cmd::update_github_sync_settings,
            sync_cmd::update_sync_preferences,
            sync_cmd::update_webdav_sync_settings,
            sync_cmd::export_playlists,
            sync_cmd::import_playlists,
            sync_cmd::export_config,
            sync_cmd::import_config,
            sync_cmd::get_webdav_sync_config,
            sync_cmd::configure_webdav_sync,
            sync_cmd::sync_webdav,
            sync_cmd::disconnect_webdav_sync,
            download_cmd::download_track,
            download_cmd::list_downloads,
            download_cmd::validate_downloads,
            download_cmd::delete_download,
            download_cmd::cancel_download,
            download_cmd::cancel_all_downloads,
            download_cmd::set_download_dir,
            download_cmd::get_default_download_dir,
            download_cmd::reveal_file,
            lan_cmd::lan_state,
            lan_cmd::lan_host,
            lan_cmd::lan_join,
            lan_cmd::lan_leave,
            lan_cmd::lan_discovery,
            lan_cmd::lan_request_playback,
            lan_cmd::lan_queue_edit,
            lan_cmd::lan_set_permissions,
            lan_cmd::lan_set_volume,
            lan_cmd::lan_nudge,
            lan_cmd::lan_sync,
            lan_cmd::lan_suspend,
            lan_cmd::lan_publish_source,
            lan_cmd::lan_source_failed,
            listen_together_cmd::lt_create_room,
            listen_together_cmd::lt_join_room,
            listen_together_cmd::lt_get_room_state,
            listen_together_cmd::lt_connect_ws,
            listen_together_cmd::lt_disconnect_ws,
            listen_together_cmd::lt_leave_room,
            listen_together_cmd::lt_send_event,
            listen_together_cmd::lt_send_control,
            listen_together_cmd::lt_send_ping,
            stats_cmd::record_playback_session,
            stats_cmd::record_playback_sessions,
            stats_cmd::get_playback_stats,
            stats_cmd::get_playback_stats_overview,
            stats_cmd::clear_playback_stats,
            stats_cmd::remove_playback_stats,
            stats_cmd::playback_stats_identity_key,
            stats_cmd::get_playback_stat_tracks,
            play_history_cmd::scrobble_netease_play,
            play_history_cmd::resolve_bili_play_history_target,
            play_history_cmd::report_bili_play_heartbeat,
            play_history_cmd::begin_play_history_session,
            play_history_cmd::end_play_history_session,
            user_data_cmd::load_user_data_snapshot,
            user_data_cmd::import_legacy_user_data,
            user_data_cmd::save_playback_state,
            user_data_cmd::record_play_history,
            user_data_cmd::update_play_history_metadata,
            user_data_cmd::remove_play_history,
            user_data_cmd::clear_play_history,
            user_data_cmd::replace_play_history,
            user_data_cmd::set_lyric_offset,
            user_data_cmd::replace_lyric_offsets,
            user_data_cmd::get_bili_video_skip_rules,
            user_data_cmd::get_bili_video_skip_targets,
            user_data_cmd::get_bili_sponsor_segments,
            user_data_cmd::set_bili_video_skip_rule,
            cache_cmd::cache_get,
            cache_cmd::cache_put,
            cache_cmd::cache_remove,
            tray_cmd::publish_tray_snapshot,
            tray_cmd::get_tray_popup_state,
            tray_cmd::tray_popup_ready,
            tray_cmd::tray_popup_action,
            tray_cmd::quit_app,
            tray_cmd::tray_available,
            update_cmd::update_check,
            update_cmd::update_download,
            update_cmd::update_cancel,
            update_cmd::update_install,
            mouse_cmd::set_global_mouse_shortcuts,
            ]);
            move |invoke: tauri::ipc::Invoke<tauri::Wry>| {
                let label = invoke.message.webview().label().to_string();
                if !window_command_allowed(&label, invoke.message.command()) {
                    let command = invoke.message.command().to_string();
                    log::warn!(
                        target: "security",
                        "已拦截非主窗口 '{label}' 的 IPC 调用: {command}"
                    );
                    invoke
                        .resolver
                        .reject(format!("IPC not allowed from window '{label}'"));
                    return true;
                }
                app_handler(invoke)
            }
        })
        .build(context)
        // 单实例检查在 build() 里，二次启动已经在那里退出：走到这里的是唯一的实例，从现在起记作一次启动
        .inspect(|_| neri_player_desktop::startup::guard::mark_primary_instance())
        .unwrap_or_else(|error| neri_player_desktop::startup::exit_on_startup_failure(error))
        .run(|app_handle, event| match event {
            // 窗口与 setup 都已成功，之后的致命错误不再算启动失败
            tauri::RunEvent::Ready => neri_player_desktop::startup::mark_started(),
            tauri::RunEvent::ExitRequested { code, .. } => {
                if code == Some(tauri::RESTART_EXIT_CODE) {
                    neri_player_desktop::startup::autostart::before_restart(app_handle);
                }
                // 退出前 flush 一次轮转 Cookie：60s 定时器之外，退出前最后一窗口的
                // Set-Cookie 轮换令牌若不落盘，下次启动会重放旧令牌导致偶发掉登录（AU-05）
                let state = app_handle.state::<AppState>();
                auth_cmd::persist_rotated_cookies(app_handle, state.inner());
            }
            tauri::RunEvent::WindowEvent {
                label,
                event: WindowEvent::CloseRequested { api, .. },
                ..
            } if label == "main" && tray_cmd::is_available() => {
                // 关闭主窗口 = 收进托盘，播放继续；是否改为退出由前端按设置决定（quit_app）。
                // 没有托盘时不拦截：前端挂上后由它走退出流程（tray_available），没挂上就直接关窗退出。
                // prevent_close 在 GTK 层真正取消 delete-event，不会重发；前端若在 JS 侧
                // hide()/close() 回退会与平台关闭状态互扰，在 WebKitGTK 下造成
                // CloseRequested 死循环并拖垮 GPU 上下文。桌面歌词、托盘面板照常关闭销毁
                api.prevent_close();
                tray_cmd::hide_main_window(app_handle);
            }
            tauri::RunEvent::WindowEvent {
                label,
                event: WindowEvent::Focused(true),
                ..
            } if label == "main" => {
                reapply_traffic_lights(app_handle);
                tray_cmd::main_window_focused(app_handle)
            }
            // AppKit 在改尺寸、换屏、切换外观后会把红绿灯放回默认位置
            #[cfg(target_os = "macos")]
            tauri::RunEvent::WindowEvent {
                label,
                event:
                    WindowEvent::Resized(_)
                    | WindowEvent::ScaleFactorChanged { .. }
                    | WindowEvent::ThemeChanged(_)
                    | WindowEvent::Focused(false),
                ..
            } if label == "main" => reapply_traffic_lights(app_handle),
            tauri::RunEvent::WindowEvent {
                label,
                event: WindowEvent::Destroyed,
                ..
            } if label == "main" => {
                // 主窗口销毁时一并关闭桌面歌词窗口与托盘面板
                for child in [desktop_lyrics_cmd::WINDOW_LABEL, tray_cmd::POPUP_LABEL] {
                    if let Some(window) = app_handle.get_webview_window(child) {
                        let _ = window.close();
                    }
                }
            }
            // 主窗口收进托盘后点 Dock 图标恢复
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen { .. } => tray_cmd::show_main_window(app_handle),
            _ => {}
        });
}

/// 窗口最小化时告诉 WebView2 页面不可见，恢复时再设回可见
///
/// WebView2 不会自己察觉窗口最小化：页面仍报告可见，并按没有 vsync 的 300 多帧每秒驱动 rAF、
/// 动画与合成，只放着听歌也要吃掉半个核。设为不可见后 Chromium 暂停这些渲染；计时器节流已在
/// 启动参数里关掉，播放、桌面歌词等后台逻辑照常运行。
#[cfg(windows)]
fn pause_rendering_while_minimized(window: tauri::WebviewWindow) {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let visible = Arc::new(AtomicBool::new(true));
    let handle = window.clone();
    window.on_window_event(move |event| {
        if !matches!(event, tauri::WindowEvent::Resized(_)) {
            return;
        }
        let show = !handle.is_minimized().unwrap_or(false);
        if visible.swap(show, Ordering::AcqRel) == show {
            return;
        }
        let result = handle.with_webview(move |webview| {
            // SAFETY: with_webview 的回调在 UI 线程上执行，控制器在窗口存活期间有效
            if let Err(error) = unsafe { webview.controller().SetIsVisible(show) } {
                log::warn!(target: "window", "WebView2 visibility not set to {show}: {error}");
            }
        });
        match result {
            Ok(()) => log::info!(
                target: "window",
                "webview rendering {}",
                if show { "resumed" } else { "paused while minimized" },
            ),
            Err(error) => log::warn!(
                target: "window",
                "could not reach the webview to set visibility {show}: {error}",
            ),
        }
    });
}

/// 桌面歌词窗口只能读自己的快照、报告解锁按钮位置、把工具栏操作转给主窗口；
/// 托盘面板只能读自己的状态、报告就绪、发出菜单动作
fn window_command_allowed(label: &str, command: &str) -> bool {
    label == "main"
        || (label == desktop_lyrics_cmd::WINDOW_LABEL
            && matches!(
                command,
                "get_desktop_lyrics_snapshot"
                    | "desktop_lyrics_action"
                    | "desktop_lyrics_hit_region"
            ))
        || (label == tray_cmd::POPUP_LABEL
            && matches!(
                command,
                "get_tray_popup_state" | "tray_popup_ready" | "tray_popup_action"
            ))
}

/// 把主窗口红绿灯重新摆回 tauri.conf.json 里配置的位置（非 macOS 为空操作）
fn reapply_traffic_lights(app: &tauri::AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    if let Some((x, _)) = neri_player_desktop::macos_traffic_lights::configured_position(app) {
        neri_player_desktop::macos_traffic_lights::apply(&window, x);
    }
}

#[cfg(test)]
mod tests {
    use super::{classify_playback_finish, PlaybackFinishState};

    /// macOS 14+ 的 WKWebView 默认在窗口隐藏后挂起整个页面进程：收进托盘时前端计时器全停，
    /// 挂起久了再显示窗口会停在一片背景色上。主窗口必须关掉这项挂起，帧循环已按
    /// document.hidden 自行暂停，不会因此空转
    #[test]
    fn main_window_is_not_suspended_while_hidden() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).expect("tauri.conf.json");
        let windows = config["app"]["windows"].as_array().expect("windows");
        let main = windows
            .iter()
            .find(|window| window["label"].as_str().unwrap_or("main") == "main")
            .expect("main window");
        assert_eq!(main["backgroundThrottling"], "disabled");
    }

    #[test]
    fn desktop_lyrics_window_only_reads_its_snapshot() {
        assert!(super::window_command_allowed(
            "main",
            "publish_desktop_lyrics",
        ));
        assert!(super::window_command_allowed(
            "desktop-lyrics",
            "get_desktop_lyrics_snapshot",
        ));
        assert!(super::window_command_allowed(
            "desktop-lyrics",
            "desktop_lyrics_action"
        ));
        assert!(super::window_command_allowed(
            "desktop-lyrics",
            "desktop_lyrics_hit_region"
        ));
        assert!(!super::window_command_allowed(
            "desktop-lyrics",
            "set_desktop_lyrics_lock"
        ));
        assert!(!super::window_command_allowed("desktop-lyrics", "play_url"));
        assert!(!super::window_command_allowed(
            "desktop-lyrics",
            "publish_desktop_lyrics",
        ));
        assert!(!super::window_command_allowed(
            "youtube-login",
            "get_desktop_lyrics_snapshot",
        ));
    }

    #[test]
    fn tray_popup_only_reads_its_state_and_sends_actions() {
        assert!(super::window_command_allowed(
            "tray-popup",
            "get_tray_popup_state"
        ));
        assert!(super::window_command_allowed(
            "tray-popup",
            "tray_popup_ready"
        ));
        assert!(super::window_command_allowed(
            "tray-popup",
            "tray_popup_action"
        ));
        assert!(!super::window_command_allowed(
            "tray-popup",
            "publish_tray_snapshot"
        ));
        assert!(!super::window_command_allowed("tray-popup", "quit_app"));
        assert!(!super::window_command_allowed("tray-popup", "play_url"));
        assert!(!super::window_command_allowed(
            "desktop-lyrics",
            "tray_popup_action"
        ));
    }

    #[test]
    fn unknown_duration_eof_ends_track() {
        assert_eq!(
            classify_playback_finish(true, true, 10_000, 0, Some(8), Some(8)),
            PlaybackFinishState::Ended,
        );
    }

    #[test]
    fn known_duration_near_end_eof_ends_track() {
        assert_eq!(
            classify_playback_finish(true, true, 97_000, 100_000, Some(8), Some(8)),
            PlaybackFinishState::Ended,
        );
    }

    #[test]
    fn known_duration_middle_eof_is_stalled() {
        assert_eq!(
            classify_playback_finish(true, true, 30_000, 100_000, Some(8), Some(8)),
            PlaybackFinishState::Stalled,
        );
    }

    #[test]
    fn previous_track_eof_does_not_end_a_new_loaded_track() {
        assert_eq!(
            classify_playback_finish(true, true, 97_000, 100_000, Some(8), Some(9)),
            PlaybackFinishState::None,
        );
    }

    #[test]
    fn previous_track_middle_eof_does_not_stall_a_new_loaded_track() {
        assert_eq!(
            classify_playback_finish(true, true, 30_000, 100_000, Some(8), Some(9)),
            PlaybackFinishState::None,
        );
    }

    #[test]
    fn unloaded_track_does_not_accept_a_delayed_eof() {
        assert_eq!(
            classify_playback_finish(true, true, 97_000, 100_000, Some(8), None),
            PlaybackFinishState::None,
        );
    }

    #[test]
    fn finish_query_without_a_loaded_generation_cannot_end_playback() {
        for loaded_generation in [None, Some(8)] {
            assert_eq!(
                classify_playback_finish(true, true, 97_000, 100_000, None, loaded_generation),
                PlaybackFinishState::None,
            );
        }
    }
}
