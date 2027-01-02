//! 前端可调用的命令注册表，以及按调用方窗口放行的安全护栏。
//!
//! Tauri 无条件向每个 webview（含加载第三方远端页面的登录窗口）注入 IPC 脚本，且应用自定义命令
//! 不经 ACL 校验。只放行主窗口调用命令，阻止登录页（music.163.com / passport.bilibili.com /
//! accounts.google.com）上的任意 JS 越权调用 save_file_bytes 等命令写/读任意文件或导出凭据。
//! 桌面歌词窗口与托盘面板只开放各自读快照、报告状态的几条命令

use tauri::ipc::Invoke;
use tauri::Wry;

use crate::commands::discover::{comment_cmd, explore_cmd, recommend_cmd, search_cmd};
use crate::commands::{
    auth_cmd, cache_cmd, debug_cmd, desktop_lyrics_cmd, download_cmd, external_cmd, image_cmd,
    lan_cmd, library_cmd, listen_together_cmd, local_files_cmd, lyrics_api_cmd, lyrics_cmd,
    mod_cmd, mouse_cmd, neural_cmd, play_history_cmd, playback_fallback_cmd, player_cmd,
    playlist_undo_cmd, settings_cmd, stats_cmd, storage_cmd, subsonic_cmd, sync_cmd, tray_cmd,
    update_cmd, user_data_cmd,
};

type Handler = Box<dyn Fn(Invoke<Wry>) -> bool + Send + Sync + 'static>;

/// 交给 `tauri::Builder::invoke_handler` 的入口：先校验调用方窗口，再分发到命令
pub fn invoke_handler() -> impl Fn(Invoke<Wry>) -> bool + Send + Sync + 'static {
    let app_handler = commands();
    move |invoke: Invoke<Wry>| {
        let label = invoke.message.webview().label().to_string();
        if !window_command_allowed(&label, invoke.message.command()) {
            let command = invoke.message.command().to_string();
            log::warn!(target: "security", "已拦截非主窗口 '{label}' 的 IPC 调用: {command}");
            invoke
                .resolver
                .reject(format!("IPC not allowed from window '{label}'"));
            return true;
        }
        app_handler(invoke)
    }
}

/// 桌面歌词窗口只能读自己的快照、报告解锁按钮位置、把工具栏操作转给主窗口；
/// 托盘面板只能读自己的状态、报告就绪、发出菜单动作
pub fn window_command_allowed(label: &str, command: &str) -> bool {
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

/// 全部命令；新增命令登记在这里（tools/quality/ipc_contract.py 据此核对前后端三方一致）
fn commands() -> Handler {
    Box::new(tauri::generate_handler![
        desktop_lyrics_cmd::open_desktop_lyrics,
        desktop_lyrics_cmd::close_desktop_lyrics,
        desktop_lyrics_cmd::publish_desktop_lyrics,
        desktop_lyrics_cmd::get_desktop_lyrics_snapshot,
        desktop_lyrics_cmd::set_desktop_lyrics_lock,
        desktop_lyrics_cmd::desktop_lyrics_hit_region,
        desktop_lyrics_cmd::desktop_lyrics_action,
        // 供其他软件读取歌词的本地接口
        lyrics_api_cmd::publish_local_lyrics,
        lyrics_api_cmd::get_local_lyrics_api_status,
        lyrics_api_cmd::get_local_lyrics_api_token,
        lyrics_api_cmd::reset_local_lyrics_api_token,
        player_cmd::trace_playback_ui,
        player_cmd::begin_playback_request,
        player_cmd::abandon_previous_playback,
        player_cmd::play_file,
        player_cmd::play_cached_audio,
        player_cmd::play_cached_audio_candidates,
        player_cmd::has_cached_audio,
        player_cmd::adopt_cached_audio,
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
        player_cmd::set_audio_level_wanted,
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
        local_files_cmd::import_m3u_playlist,
        local_files_cmd::export_playlist_m3u,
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
        playlist_undo_cmd::add_tracks_with_marks,
        playlist_undo_cmd::take_back_marked_tracks,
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
        external_cmd::open_external_url,
        image_cmd::fetch_bilibili_cover,
        lyrics_cmd::parse_lrc_content,
        lyrics_cmd::load_lyrics_file,
        lyrics_cmd::export_lyrics_lrc,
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
        recommend_cmd::get_netease_roaming_songs,
        recommend_cmd::get_netease_daily_history_dates,
        recommend_cmd::get_netease_daily_history_songs,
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
        recommend_cmd::get_youtube_track_album,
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
        download_cmd::handover::replace_download,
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
        stats_cmd::query_playback_history,
        stats_cmd::get_track_playback_stat,
        stats_cmd::get_tracks_playback_plays,
        stats_cmd::clear_playback_stats,
        stats_cmd::remove_playback_stats,
        stats_cmd::playback_stats_identity_key,
        stats_cmd::get_playback_stat_tracks,
        stats_cmd::moods::lookup_track_mood,
        stats_cmd::moods::analyze_track_mood,
        stats_cmd::moods::stop_mood_analysis,
        stats_cmd::moods::get_track_moods,
        stats_cmd::moods::get_song_analysis,
        stats_cmd::moods::backfill_track_moods,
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
        user_data_cmd::rebase_lyric_offsets,
        user_data_cmd::get_bili_video_skip_rules,
        user_data_cmd::get_bili_video_skip_targets,
        user_data_cmd::get_bili_sponsor_segments,
        user_data_cmd::set_bili_video_skip_rule,
        user_data_cmd::get_dislikes,
        user_data_cmd::set_song_dislike,
        user_data_cmd::set_artist_dislike,
        user_data_cmd::record_dislike_outcome,
        cache_cmd::cache_get,
        cache_cmd::cache_put,
        cache_cmd::cache_remove,
        tray_cmd::publish_tray_snapshot,
        tray_cmd::get_tray_popup_state,
        tray_cmd::tray_popup_ready,
        tray_cmd::tray_popup_action,
        mod_cmd::mod_connect,
        mod_cmd::mod_set_language,
        mod_cmd::mod_list,
        mod_cmd::mod_set_enabled,
        mod_cmd::mod_disable_all,
        mod_cmd::mod_set_granted,
        mod_cmd::mod_ask_again,
        mod_cmd::mod_set_lx_mode,
        mod_cmd::mod_set_quality,
        mod_cmd::mod_set_synced,
        mod_cmd::mod_likes,
        mod_cmd::mod_keep_likes,
        mod_cmd::lx_search,
        mod_cmd::mod_choose_home,
        mod_cmd::mod_halts_seen,
        mod_cmd::mod_uninstall,
        mod_cmd::mod_settings,
        mod_cmd::mod_set_setting,
        mod_cmd::mod_press_setting,
        mod_cmd::mod_storage_size,
        mod_cmd::mod_clear_storage,
        mod_cmd::mod_logs,
        mod_cmd::mod_clear_logs,
        mod_cmd::mod_report,
        mod_cmd::mod_call,
        mod_cmd::mod_tapped,
        mod_cmd::mod_emit,
        mod_cmd::mod_report_start,
        mod_cmd::mod_tell,
        mod_cmd::mod_abandon,
        mod_cmd::mod_set_busy,
        mod_cmd::mod_answer,
        mod_cmd::mod_mark_media,
        mod_cmd::mod_open_page,
        mod_cmd::mod_inspect,
        mod_cmd::mod_discard,
        mod_cmd::mod_install,
        mod_cmd::mod_export_name,
        mod_cmd::mod_export,
        mod_cmd::mod_source,
        mod_cmd::mod_login,
        mod_cmd::mod_login_qr,
        mod_cmd::mod_login_check,
        mod_cmd::mod_login_web,
        mod_cmd::mod_login_web_confirm,
        mod_cmd::mod_logout,
        subsonic_cmd::list_subsonic_servers,
        subsonic_cmd::add_subsonic_server,
        subsonic_cmd::update_subsonic_server,
        subsonic_cmd::remove_subsonic_server,
        subsonic_cmd::browse_subsonic_server,
        subsonic_cmd::get_subsonic_audio_source,
        subsonic_cmd::fetch_subsonic_lyrics,
        subsonic_cmd::scrobble_subsonic_song,
        tray_cmd::quit_app,
        tray_cmd::tray_available,
        tray_cmd::lightweight::release_main_window,
        tray_cmd::page_visibility::recover_page_rendering,
        tray_cmd::page_visibility::reveal_main_window,
        neural_cmd::get_neural_support,
        neural_cmd::install_neural_model,
        neural_cmd::cancel_neural_install,
        neural_cmd::import_neural_models,
        neural_cmd::remove_neural_model,
        neural_cmd::configure_karaoke,
        neural_cmd::set_karaoke_levels,
        neural_cmd::get_karaoke_status,
        neural_cmd::align_lyrics,
        neural_cmd::offer_alignment_audio,
        neural_cmd::stop_lyric_alignment,
        neural_cmd::restore_lyric_times,
        neural_cmd::forget_lyric_alignment,
        update_cmd::update_set_proxies,
        update_cmd::update_check,
        update_cmd::update_download,
        update_cmd::update_cancel,
        update_cmd::update_install,
        mouse_cmd::set_global_mouse_shortcuts,
    ])
}

#[cfg(test)]
mod tests {
    use super::window_command_allowed;

    #[test]
    fn desktop_lyrics_window_only_reads_its_snapshot() {
        assert!(window_command_allowed("main", "publish_desktop_lyrics"));
        assert!(window_command_allowed(
            "desktop-lyrics",
            "get_desktop_lyrics_snapshot"
        ));
        assert!(window_command_allowed(
            "desktop-lyrics",
            "desktop_lyrics_action"
        ));
        assert!(window_command_allowed(
            "desktop-lyrics",
            "desktop_lyrics_hit_region"
        ));
        assert!(!window_command_allowed(
            "desktop-lyrics",
            "set_desktop_lyrics_lock"
        ));
        assert!(!window_command_allowed("desktop-lyrics", "play_url"));
        assert!(!window_command_allowed(
            "desktop-lyrics",
            "publish_desktop_lyrics"
        ));
        assert!(!window_command_allowed(
            "youtube-login",
            "get_desktop_lyrics_snapshot"
        ));
    }

    #[test]
    fn tray_popup_only_reads_its_state_and_sends_actions() {
        assert!(window_command_allowed("tray-popup", "get_tray_popup_state"));
        assert!(window_command_allowed("tray-popup", "tray_popup_ready"));
        assert!(window_command_allowed("tray-popup", "tray_popup_action"));
        assert!(!window_command_allowed(
            "tray-popup",
            "publish_tray_snapshot"
        ));
        assert!(!window_command_allowed("tray-popup", "quit_app"));
        assert!(!window_command_allowed("tray-popup", "play_url"));
        assert!(!window_command_allowed(
            "desktop-lyrics",
            "tray_popup_action"
        ));
    }

    #[test]
    fn only_the_main_window_reads_the_lyrics_api_token() {
        for command in ["get_local_lyrics_api_token", "reset_local_lyrics_api_token"] {
            assert!(window_command_allowed("main", command));
            for label in ["desktop-lyrics", "tray-popup", "youtube-login"] {
                assert!(!window_command_allowed(label, command), "{label}");
            }
        }
    }

    #[test]
    fn login_and_unknown_windows_cannot_call_anything() {
        for label in [
            "netease-login",
            "bilibili-login",
            "youtube-login",
            "po-token",
            "",
        ] {
            assert!(!window_command_allowed(label, "save_file_bytes"), "{label}");
            assert!(!window_command_allowed(label, "export_config"), "{label}");
        }
    }
}
