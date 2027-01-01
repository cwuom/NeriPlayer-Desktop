use super::{
    github_config_store_value, webdav_config_store_value, ConfigGitHubSync, ConfigSyncPreferences,
    ConfigWebDavSync, DesktopConfigFile, CONFIG_FILE_KIND, CONFIG_FILE_VERSION,
};
use crate::settings::store::AppSettings;
use neri_model::sync::models::{GitHubSyncConfig, SyncPreferencesConfig, WebDavSyncConfig};
use neri_platform::auth::state::AuthState;

#[test]
fn github_rate_limits_persist_a_cooldown_but_token_expiry_does_not() {
    use neri_common::error::AppError;
    use neri_common::sync_failure::SyncFailure;
    let now = 1_800_000_000_000;
    let limited = AppError::Sync(SyncFailure::GitHubRateLimited {
        status: 429,
        retry_at_ms: now + 30_000,
        automatic: true,
    });
    let (error, cooldown) = super::classify_github_sync_failure(limited, None, "owner/repo", now);
    let cooldown = cooldown.expect("a rate limit must persist a cooldown");
    assert_eq!(
        cooldown.retry_at_ms,
        now + 60_000,
        "the first backoff is one minute"
    );
    assert_eq!(
        error.to_string(),
        format!("GITHUB_RATE_LIMITED:{}:1", now + 60_000)
    );

    let (error, cooldown) = super::classify_github_sync_failure(
        AppError::Sync(SyncFailure::GitHubTokenExpired),
        Some(&cooldown),
        "owner/repo",
        now,
    );
    assert!(cooldown.is_none());
    assert_eq!(error.to_string(), "GITHUB_TOKEN_EXPIRED");
    assert_eq!(
        super::github_cooldown_target(&GitHubSyncConfig {
            owner: " Owner ".into(),
            repo: "Repo".into(),
            ..Default::default()
        }),
        "owner/repo"
    );
}

#[test]
fn upgrade_approval_requires_the_all_devices_confirmation() {
    assert!(super::ensure_all_devices_updated(false).is_err());
    assert!(super::ensure_all_devices_updated(true).is_ok());
}

#[test]
fn only_the_rejected_github_token_is_cleared() {
    let rejected = GitHubSyncConfig {
        token: "old".into(),
        owner: "owner".into(),
        repo: "repo".into(),
        auto_sync: true,
        ..Default::default()
    };
    let mut current = rejected.clone();
    assert!(super::clear_rejected_github_token(&mut current, &rejected));
    assert!(current.token.is_empty());
    assert_eq!(
        (current.owner.as_str(), current.repo.as_str()),
        ("owner", "repo")
    );
    assert!(!super::github_sync_configured(&current));

    let mut replaced = GitHubSyncConfig {
        token: "new".into(),
        ..rejected.clone()
    };
    assert!(!super::clear_rejected_github_token(
        &mut replaced,
        &rejected
    ));
    assert_eq!(
        replaced.token, "new",
        "a token replaced during the sync must survive"
    );
}

#[test]
fn validated_token_without_a_repository_is_not_a_configured_sync_target() {
    let mut config = GitHubSyncConfig::default();
    assert!(!super::github_sync_configured(&config));
    config.token = "fixture-token".into();
    config.owner = "owner".into();
    assert!(!super::github_sync_configured(&config));
    config.repo = "repo".into();
    assert!(super::github_sync_configured(&config));
    config.owner = " ".into();
    assert!(!super::github_sync_configured(&config));
}

#[test]
fn connection_preference_aba_preserves_last_user_choice() {
    let mut generations = super::ConfigRequestGenerations::default();
    let started = generations.github_preferences;
    let request = generations.begin(super::ConfigProvider::GitHub).unwrap();
    let mut current = GitHubSyncConfig {
        auto_sync: false,
        ..Default::default()
    };
    super::advance_preference_revision(&mut generations.github_preferences.auto_sync).unwrap();
    current.auto_sync = true;
    super::advance_preference_revision(&mut generations.github_preferences.auto_sync).unwrap();
    current.auto_sync = false;
    let proposed = GitHubSyncConfig {
        auto_sync: true,
        data_saver: true,
        ..Default::default()
    };
    let result = super::github_connection_preferences(
        started,
        generations.github_preferences,
        &current,
        proposed,
    );
    assert!(!result.auto_sync);
    generations.complete(request, || Ok(())).unwrap();
    let started = generations.webdav_preferences;
    let request = generations.begin(super::ConfigProvider::WebDav).unwrap();
    let mut current = WebDavSyncConfig {
        auto_sync: false,
        ..Default::default()
    };
    super::advance_preference_revision(&mut generations.webdav_preferences.auto_sync).unwrap();
    current.auto_sync = true;
    super::advance_preference_revision(&mut generations.webdav_preferences.auto_sync).unwrap();
    current.auto_sync = false;
    let proposed = WebDavSyncConfig {
        auto_sync: true,
        ..Default::default()
    };
    let result = super::webdav_connection_preferences(
        started,
        generations.webdav_preferences,
        &current,
        proposed,
    );
    assert!(!result.auto_sync);
    generations.complete(request, || Ok(())).unwrap();
}

#[test]
fn token_validation_clears_previous_target_only_when_identity_changes() {
    let original = GitHubSyncConfig {
        token: "old token".into(),
        owner: "old owner".into(),
        repo: "old repo".into(),
        last_remote_sha: "old sha".into(),
        last_sync_time: 42,
        auto_sync: true,
        data_saver: true,
        silent_failures: true,
        history_update_mode: "every_15_minutes".into(),
    };
    for (token, owner, changed) in [
        ("old token", "old owner", false),
        ("new token", "old owner", true),
        ("old token", "new owner", true),
    ] {
        let validated =
            super::validated_github_identity(original.clone(), token.into(), owner.into());
        assert_eq!(validated.token, token);
        assert_eq!(validated.owner, owner);
        assert_eq!(validated.repo, if changed { "" } else { "old repo" });
        assert_eq!(
            validated.last_remote_sha,
            if changed { "" } else { "old sha" }
        );
        assert_eq!(validated.last_sync_time, if changed { 0 } else { 42 });
        assert_eq!(validated.auto_sync, !changed);
        assert!(validated.data_saver);
        assert!(validated.silent_failures);
        assert_eq!(validated.history_update_mode, "every_15_minutes");
    }
}

#[test]
fn new_connection_defaults_are_preserved_without_preference_changes() {
    let started = GitHubSyncConfig::default();
    let proposed = GitHubSyncConfig {
        token: "new".into(),
        owner: "new".into(),
        repo: "new".into(),
        auto_sync: true,
        data_saver: true,
        ..Default::default()
    };
    let result = super::github_connection_preferences(
        super::GitHubPreferenceRevisions::default(),
        super::GitHubPreferenceRevisions::default(),
        &started,
        proposed,
    );
    assert!(result.auto_sync);
    assert!(result.data_saver);
    let started = WebDavSyncConfig::default();
    let proposed = WebDavSyncConfig {
        server_url: "https://new.invalid/".into(),
        auto_sync: true,
        ..Default::default()
    };
    let result = super::webdav_connection_preferences(
        super::WebDavPreferenceRevisions::default(),
        super::WebDavPreferenceRevisions::default(),
        &started,
        proposed,
    );
    assert!(result.auto_sync);
    assert!(!result.data_saver);
}

#[test]
fn connection_completion_preserves_changed_preferences_and_new_identity() {
    let started = GitHubSyncConfig {
        auto_sync: true,
        data_saver: true,
        history_update_mode: "immediate".into(),
        ..Default::default()
    };
    let current = GitHubSyncConfig {
        auto_sync: false,
        data_saver: false,
        silent_failures: true,
        history_update_mode: "every_15_minutes".into(),
        ..started.clone()
    };
    let proposed = GitHubSyncConfig {
        token: "new".into(),
        owner: "new owner".into(),
        repo: "new repo".into(),
        auto_sync: true,
        data_saver: true,
        ..Default::default()
    };
    let revisions = super::GitHubPreferenceRevisions {
        auto_sync: 1,
        data_saver: 1,
        silent_failures: 1,
        history_update_mode: 1,
    };
    let result = super::github_connection_preferences(
        super::GitHubPreferenceRevisions::default(),
        revisions,
        &current,
        proposed,
    );
    assert!(!result.auto_sync);
    assert!(!result.data_saver);
    assert!(result.silent_failures);
    assert_eq!(result.history_update_mode, "every_15_minutes");
    assert_eq!(result.token, "new");
    assert_eq!(result.owner, "new owner");
    assert_eq!(result.repo, "new repo");
    let started = WebDavSyncConfig {
        auto_sync: true,
        ..Default::default()
    };
    let current = WebDavSyncConfig {
        auto_sync: false,
        data_saver: true,
        ..started.clone()
    };
    let proposed = WebDavSyncConfig {
        server_url: "https://new.invalid/".into(),
        username: "new".into(),
        password: "new".into(),
        auto_sync: true,
        ..Default::default()
    };
    let revisions = super::WebDavPreferenceRevisions {
        auto_sync: 1,
        data_saver: 1,
    };
    let result = super::webdav_connection_preferences(
        super::WebDavPreferenceRevisions::default(),
        revisions,
        &current,
        proposed,
    );
    assert!(!result.auto_sync);
    assert!(result.data_saver);
    assert_eq!(result.server_url, "https://new.invalid/");
    assert_eq!(result.username, "new");
    assert_eq!(result.password, "new");
}

#[test]
fn config_requests_reverse_completion_rejects_old_save() {
    let mut generations = super::ConfigRequestGenerations::default();
    let old = generations.begin(super::ConfigProvider::GitHub).unwrap();
    let new = generations.begin(super::ConfigProvider::GitHub).unwrap();
    let mut stored = "initial";
    generations
        .complete(new, || {
            stored = "new";
            Ok(())
        })
        .unwrap();
    assert!(generations
        .complete(old, || {
            stored = "old";
            Ok(())
        })
        .is_err());
    assert_eq!(stored, "new");
}

#[test]
fn config_request_after_disconnect_cannot_restore_identity() {
    for provider in [super::ConfigProvider::GitHub, super::ConfigProvider::WebDav] {
        let mut generations = super::ConfigRequestGenerations::default();
        let pending = generations.begin(provider).unwrap();
        generations.invalidate(provider).unwrap();
        let mut stored = None;
        assert!(generations
            .complete(pending, || {
                stored = Some("old credential");
                Ok(())
            })
            .is_err());
        assert!(stored.is_none());
    }
}

#[test]
fn config_import_invalidates_both_and_preserves_newer_provider_intent() {
    let mut generations = super::ConfigRequestGenerations::default();
    let pending_github = generations.begin(super::ConfigProvider::GitHub).unwrap();
    let pending_webdav = generations.begin(super::ConfigProvider::WebDav).unwrap();
    let import_github = generations.begin(super::ConfigProvider::GitHub).unwrap();
    let import_webdav = generations.begin(super::ConfigProvider::WebDav).unwrap();
    let mut github = "old";
    let mut webdav = "old";
    assert!(generations
        .complete(pending_github, || {
            github = "pending";
            Ok(())
        })
        .is_err());
    assert!(generations
        .complete(pending_webdav, || {
            webdav = "pending";
            Ok(())
        })
        .is_err());
    let newer = generations.begin(super::ConfigProvider::GitHub).unwrap();
    generations
        .complete(newer, || {
            github = "newer";
            Ok(())
        })
        .unwrap();
    assert!(generations
        .complete(import_github, || {
            github = "imported";
            Ok(())
        })
        .is_err());
    generations
        .complete(import_webdav, || {
            webdav = "imported";
            Ok(())
        })
        .unwrap();
    assert_eq!(github, "newer");
    assert_eq!(webdav, "imported");
}

#[test]
fn config_providers_are_independent_and_preferences_do_not_invalidate_requests() {
    let mut generations = super::ConfigRequestGenerations::default();
    let github = generations.begin(super::ConfigProvider::GitHub).unwrap();
    let webdav = generations.begin(super::ConfigProvider::WebDav).unwrap();
    let github_read = generations.snapshot(super::ConfigProvider::GitHub);
    let webdav_read = generations.snapshot(super::ConfigProvider::WebDav);
    let auto_sync = false;
    super::advance_preference_revision(&mut generations.sync_preferences_revision).unwrap();
    assert_eq!(generations.sync_preferences_revision, 1);
    generations
        .complete(github, || {
            assert!(!auto_sync);
            Ok(())
        })
        .unwrap();
    generations
        .complete(webdav, || {
            assert!(!auto_sync);
            Ok(())
        })
        .unwrap();
    generations.complete(github_read, || Ok(())).unwrap();
    generations.complete(webdav_read, || Ok(())).unwrap();
}

#[test]
fn config_sync_and_upgrade_tickets_reject_disconnect_reconnect_aba() {
    for provider in [super::ConfigProvider::GitHub, super::ConfigProvider::WebDav] {
        let mut generations = super::ConfigRequestGenerations::default();
        let sync = generations.snapshot(provider);
        let upgrade = generations.snapshot(provider);
        generations.invalidate(provider).unwrap();
        let reconnect = generations.begin(provider).unwrap();
        let mut identity = "same target and credential";
        generations
            .complete(reconnect, || {
                identity = "same target and credential";
                Ok(())
            })
            .unwrap();
        assert_eq!(identity, "same target and credential");
        assert!(generations
            .complete(sync, || -> neri_common::error::AppResult<()> {
                panic!("ABA sync must not apply local data")
            })
            .is_err());
        assert!(generations
            .complete(upgrade, || -> neri_common::error::AppResult<()> {
                panic!("ABA upgrade must not authorize old target")
            })
            .is_err());
    }
}

#[test]
fn completion_preserves_preferences_changed_during_network_request() {
    let requested = GitHubSyncConfig {
        token: "fixture-token".into(),
        owner: "owner".into(),
        repo: "repo".into(),
        auto_sync: true,
        ..Default::default()
    };
    let mut current = requested.clone();
    current.auto_sync = false;
    current.data_saver = false;
    current.silent_failures = true;
    current.history_update_mode = "every_15_minutes".into();
    let result = super::complete_for_current_target(
        &mut current,
        &requested,
        super::same_github_target,
        || Ok(7),
        |current| {
            current.last_remote_sha = "completed".into();
            current.last_sync_time = 20;
        },
    )
    .unwrap();
    assert_eq!(result, 7);
    assert!(!current.auto_sync);
    assert!(!current.data_saver);
    assert!(current.silent_failures);
    assert_eq!(current.history_update_mode, "every_15_minutes");
    assert_eq!(current.last_remote_sha, "completed");
    assert_eq!(current.last_sync_time, 20);

    let requested = WebDavSyncConfig {
        server_url: "https://fixture.invalid/".into(),
        username: "fixture".into(),
        password: "fixture-password".into(),
        base_path: "backup".into(),
        auto_sync: true,
        ..Default::default()
    };
    let mut current = requested.clone();
    current.auto_sync = false;
    current.data_saver = false;
    super::complete_for_current_target(
        &mut current,
        &requested,
        super::same_webdav_target,
        || Ok(()),
        |current| {
            current.last_remote_fingerprint = "completed".into();
            current.last_sync_time = 20;
        },
    )
    .unwrap();
    assert!(!current.auto_sync);
    assert!(!current.data_saver);
    assert_eq!(current.last_remote_fingerprint, "completed");
    assert_eq!(current.last_sync_time, 20);
}

#[test]
fn changed_target_credentials_and_disconnect_reject_before_any_local_apply() {
    let requested = GitHubSyncConfig {
        token: "fixture-token".into(),
        owner: "owner".into(),
        repo: "repo".into(),
        ..Default::default()
    };
    for field in ["owner", "repo", "token", "disconnect"] {
        let mut current = requested.clone();
        match field {
            "owner" => current.owner = "different".into(),
            "repo" => current.repo = "different".into(),
            "token" => current.token = "different".into(),
            _ => current = GitHubSyncConfig::default(),
        }
        let before = super::github_config_store_value(&current);
        let result = super::complete_for_current_target(
            &mut current,
            &requested,
            super::same_github_target,
            || -> neri_common::error::AppResult<()> {
                panic!("stale completion must not apply local data")
            },
            |_| panic!("stale completion must not record progress"),
        );
        assert!(result.is_err(), "{field}");
        assert_eq!(super::github_config_store_value(&current), before);
        if field == "disconnect" {
            assert!(current.token.is_empty());
        }
    }
    let requested = WebDavSyncConfig {
        server_url: "https://fixture.invalid/".into(),
        username: "fixture".into(),
        password: "fixture-password".into(),
        base_path: "backup".into(),
        ..Default::default()
    };
    for field in ["server", "username", "password", "path", "disconnect"] {
        let mut current = requested.clone();
        match field {
            "server" => current.server_url = "https://different.invalid/".into(),
            "username" => current.username = "different".into(),
            "password" => current.password = "different".into(),
            "path" => current.base_path = "different".into(),
            _ => current = WebDavSyncConfig::default(),
        }
        let before = super::webdav_config_store_value(&current);
        let result = super::complete_for_current_target(
            &mut current,
            &requested,
            super::same_webdav_target,
            || -> neri_common::error::AppResult<()> {
                panic!("stale completion must not apply local data")
            },
            |_| panic!("stale completion must not record progress"),
        );
        assert!(result.is_err(), "{field}");
        assert_eq!(super::webdav_config_store_value(&current), before);
        if field == "disconnect" {
            assert!(current.password.is_empty());
        }
    }
}

#[test]
fn failed_local_apply_does_not_advance_sync_progress() {
    let requested = GitHubSyncConfig {
        token: "fixture-token".into(),
        owner: "owner".into(),
        repo: "repo".into(),
        last_sync_time: 10,
        ..Default::default()
    };
    let mut current = requested.clone();
    let result = super::complete_for_current_target(
        &mut current,
        &requested,
        super::same_github_target,
        || -> neri_common::error::AppResult<()> {
            Err(neri_common::error::AppError::Other(
                "fixture write failure".into(),
            ))
        },
        |_| panic!("failed local apply must not advance progress"),
    );
    assert!(result.is_err());
    assert_eq!(current.last_sync_time, 10);
}

#[test]
fn disconnect_serializes_with_completion_and_is_not_revived() {
    use std::sync::{mpsc, Arc};
    let requested = GitHubSyncConfig {
        token: "fixture-token".into(),
        owner: "owner".into(),
        repo: "repo".into(),
        ..Default::default()
    };
    let stored = Arc::new(parking_lot::Mutex::new(requested.clone()));
    let (entered, entered_rx) = mpsc::channel();
    let (release, release_rx) = mpsc::channel();
    let completion_store = stored.clone();
    let completion = std::thread::spawn(move || {
        super::with_sync_config(|| {
            let mut current = completion_store.lock().clone();
            super::complete_for_current_target(
                &mut current,
                &requested,
                super::same_github_target,
                || {
                    entered.send(()).unwrap();
                    release_rx
                        .recv_timeout(std::time::Duration::from_secs(5))
                        .unwrap();
                    Ok(())
                },
                |current| current.last_sync_time = 20,
            )
            .unwrap();
            *completion_store.lock() = current;
        })
    });
    entered_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let (started, started_rx) = mpsc::channel();
    let (done, done_rx) = mpsc::channel();
    let disconnect_store = stored.clone();
    let disconnect = std::thread::spawn(move || {
        started.send(()).unwrap();
        super::with_sync_config(|| *disconnect_store.lock() = GitHubSyncConfig::default());
        done.send(()).unwrap();
    });
    started_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    assert!(matches!(done_rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
    release.send(()).unwrap();
    completion.join().unwrap();
    disconnect.join().unwrap();
    let current = stored.lock();
    assert!(current.token.is_empty());
    assert!(current.owner.is_empty());
    assert_eq!(current.last_sync_time, 0);
}

#[test]
fn github_store_value_excludes_token() {
    let config = GitHubSyncConfig {
        token: "secret-token".into(),
        owner: "owner".into(),
        repo: "repo".into(),
        ..Default::default()
    };
    let value = github_config_store_value(&config);

    assert!(value.get("token").is_none());
    assert!(serde_json::to_value(&config)
        .unwrap()
        .get("token")
        .is_none());
    assert_eq!(value["owner"], "owner");
}

#[test]
fn webdav_store_value_excludes_password() {
    let config = WebDavSyncConfig {
        server_url: "https://dav.example.test".into(),
        username: "user".into(),
        password: "secret-password".into(),
        ..Default::default()
    };
    let value = webdav_config_store_value(&config);

    assert!(value.get("password").is_none());
    assert!(serde_json::to_value(&config)
        .unwrap()
        .get("password")
        .is_none());
    assert_eq!(value["serverUrl"], "https://dav.example.test");
}

#[test]
fn desktop_config_marks_pc_and_contains_sensitive_sections() {
    let value = serde_json::to_value(DesktopConfigFile {
        kind: CONFIG_FILE_KIND.into(),
        format_version: CONFIG_FILE_VERSION,
        platform: "pc".into(),
        platform_name: "NeriPlayer Desktop".into(),
        exported_at: 1,
        settings: AppSettings::default(),
        listen_together: Some(Default::default()),
        language: Some(Default::default()),
        auth: Some(AuthState::default()),
        github_sync: Some(ConfigGitHubSync {
            token: "token".into(),
            ..Default::default()
        }),
        webdav_sync: Some(ConfigWebDavSync {
            password: "password".into(),
            ..Default::default()
        }),
        sync_preferences: Some(ConfigSyncPreferences::default()),
    })
    .unwrap();

    assert_eq!(value["platform"], "pc");
    assert_eq!(value["platformName"], "NeriPlayer Desktop");
    assert_eq!(value["githubSync"]["token"], "token");
    assert_eq!(value["webdavSync"]["password"], "password");
}

#[test]
fn sync_preferences_store_value_uses_canonical_mode() {
    let value = super::sync_preferences_store_value(&SyncPreferencesConfig {
        history_update_mode: "EVERY_15_MINUTES".into(),
    });

    assert_eq!(value["historyUpdateMode"], "every_15_minutes");
}

#[test]
fn android_settings_apply_maps_known_keys_only() {
    use super::AndroidTypedSettings;
    let android = AndroidTypedSettings {
        booleans: [
            ("bypass_proxy".into(), true),
            ("usb_exclusive_playback".into(), true),
            ("netease_play_history_sync_enabled".into(), true),
            ("bili_play_history_sync_enabled".into(), false),
            ("server_play_history_sync_enabled".into(), true),
        ]
        .into_iter()
        .collect(),
        floats: [("lyric_font_scale".into(), 1.25)].into_iter().collect(),
        longs: [
            ("cloud_music_lyric_default_offset_ms".into(), 250),
            ("max_cache_size_bytes".into(), 10_737_418_240),
        ]
        .into_iter()
        .collect(),
        strings: [
            ("audio_quality".into(), "jymaster".into()),
            ("youtube_audio_quality".into(), "low".into()),
            ("theme_color_spec".into(), "SPEC_2025".into()),
        ]
        .into_iter()
        .collect(),
    };
    let mut settings = AppSettings::default();
    android.apply_to(&mut settings);

    assert!(settings.bypass_proxy);
    assert!(settings.netease_play_history_sync_enabled);
    assert!(!settings.bili_play_history_sync_enabled);
    assert!(settings.server_play_history_sync_enabled);
    assert!((settings.lyric_font_scale - 1.25).abs() < f32::EPSILON);
    assert_eq!(settings.cloud_music_offset, 250);
    assert_eq!(settings.max_cache_size, 10_240);
    assert_eq!(settings.netease_quality, "jymaster");
    assert_eq!(settings.youtube_quality, "low");
    // 未知键与桌面无关键不产生副作用
    assert!(settings.dynamic_background);
    assert_eq!(settings.theme_color, "purple");
}

#[test]
fn android_network_endpoints_are_imported_with_their_android_keys() {
    use super::AndroidTypedSettings;
    let android = AndroidTypedSettings {
        booleans: [("bypass_proxy".into(), false)].into_iter().collect(),
        floats: Default::default(),
        longs: Default::default(),
        strings: [
            (
                "network_proxy_endpoint".into(),
                "socks5://[::1]:1080".into(),
            ),
            (
                "network_doh_endpoint".into(),
                "https://dns.adguard-dns.com/dns-query".into(),
            ),
        ]
        .into_iter()
        .collect(),
    };
    let mut settings = AppSettings::default();
    android.apply_to(&mut settings);
    let settings = settings.normalized();

    assert_eq!(settings.network_proxy_endpoint, "socks5://[::1]:1080");
    assert_eq!(
        settings.network_doh_endpoint,
        "https://dns.adguard-dns.com/dns-query"
    );
    let route = crate::commands::settings_cmd::network_route(&settings);
    assert!(!route.bypass_proxy);
    assert!(!route.prefers_direct());
    assert!(route.doh.is_some());
}

#[test]
fn android_youtube_content_preferences_use_the_same_keys() {
    use super::AndroidTypedSettings;
    let android = AndroidTypedSettings {
        booleans: [
            ("youtube_hide_explicit".into(), true),
            ("youtube_hide_music_videos".into(), true),
        ]
        .into_iter()
        .collect(),
        floats: Default::default(),
        longs: Default::default(),
        strings: [
            ("youtube_content_language".into(), "ja".into()),
            ("youtube_content_country".into(), "CN".into()),
            ("youtube_playlist_suggestion_source".into(), "Tracks".into()),
        ]
        .into_iter()
        .collect(),
    };
    let mut settings = AppSettings::default();
    android.apply_to(&mut settings);
    let settings = settings.normalized();

    assert!(settings.youtube_hide_explicit);
    assert!(settings.youtube_hide_music_videos);
    assert_eq!(settings.youtube_content_language, "ja");
    // 桌面不提供 CN：gl=CN 只会拿到空目录，回到自动推导
    assert_eq!(settings.youtube_content_country, "");

    // Android 选「自动」、关掉过滤时会删键：有设置的快照里缺这几个键就回到默认，不保留本机旧值
    let automatic = AndroidTypedSettings {
        booleans: [("bypass_proxy".into(), false)].into_iter().collect(),
        floats: Default::default(),
        longs: Default::default(),
        strings: Default::default(),
    };
    let mut settings = settings;
    settings.youtube_content_country = "CA".into();
    automatic.apply_to(&mut settings);
    assert_eq!(settings.youtube_content_language, "");
    assert_eq!(settings.youtube_content_country, "");
    assert!(!settings.youtube_hide_explicit);
    assert!(!settings.youtube_hide_music_videos);

    // 没带设置分组的备份不动本机偏好
    let mut kept = AppSettings {
        youtube_content_language: "fr".into(),
        youtube_hide_explicit: true,
        ..AppSettings::default()
    };
    AndroidTypedSettings::default().apply_to(&mut kept);
    assert_eq!(kept.youtube_content_language, "fr");
    assert!(kept.youtube_hide_explicit);
}

#[test]
fn android_bili_sponsor_block_switch_is_imported_with_its_android_key() {
    use super::AndroidTypedSettings;
    let android = AndroidTypedSettings {
        booleans: [("bili_sponsor_block_enabled".into(), true)]
            .into_iter()
            .collect(),
        ..Default::default()
    };
    let mut settings = AppSettings::default();
    assert!(!settings.bili_sponsor_block_enabled);

    android.apply_to(&mut settings);

    assert!(settings.bili_sponsor_block_enabled);
}

#[test]
fn android_mood_settings_are_imported_with_their_android_keys() {
    use super::AndroidTypedSettings;
    let android = AndroidTypedSettings {
        booleans: [("track_mood_enabled".into(), false)].into_iter().collect(),
        strings: [("track_insight_source".into(), "local".into())]
            .into_iter()
            .collect(),
        ..Default::default()
    };
    let mut settings = AppSettings::default();

    android.apply_to(&mut settings);

    assert!(!settings.track_mood_enabled);
    assert_eq!(settings.track_insight_source, "local");
}

#[test]
fn android_dynamic_color_maps_to_system_mode() {
    use super::AndroidTypedSettings;
    let android = AndroidTypedSettings {
        booleans: [("dynamic_color".into(), true)].into_iter().collect(),
        floats: Default::default(),
        longs: Default::default(),
        strings: Default::default(),
    };
    let mut settings = AppSettings::default();
    android.apply_to(&mut settings);
    // Android 的 dynamic_color = Material You 跟随系统取色
    assert_eq!(settings.color_mode, "system");

    let android = AndroidTypedSettings {
        booleans: [("dynamic_color".into(), false)].into_iter().collect(),
        floats: Default::default(),
        longs: Default::default(),
        strings: Default::default(),
    };
    let mut settings = AppSettings::default();
    android.apply_to(&mut settings);
    assert_eq!(settings.color_mode, "default");
}

#[test]
fn android_config_file_parses_and_maps() {
    use super::{is_android_config, map_android_auth, AndroidConfigFile, ConfigListenTogether};
    let json = r#"{
            "kind": "moe.ouom.neriplayer.config",
            "formatVersion": 1,
            "exportedAt": 1787906559291,
            "settings": { "booleans": { "bypass_proxy": true }, "floats": {}, "ints": {}, "longs": {}, "strings": {} },
            "listenTogether": { "workerBaseUrl": "https://lt.example", "userUuid": "abc", "nickname": "me" },
            "language": { "code": "zh" },
            "neteaseAuth": { "cookies": { "MUSIC_U": "v1", "__csrf": "" }, "savedAt": 1 },
            "biliAuth": { "cookies": {}, "savedAt": 0 },
            "youTubeAuth": { "cookies": { "SAPISID": "s1" }, "authorization": "SAPISIDHASH x", "xGoogAuthUser": "2", "savedAt": 1 },
            "gitHubSync": { "token": "", "repoOwner": "", "repoName": "", "autoSyncEnabled": true, "playHistoryUpdateMode": "", "dataSaverMode": true },
            "webDavSync": { "serverUrl": "https://dav.example", "basePath": "", "username": "u", "password": "p", "autoSyncEnabled": true },
            "syncPreferences": { "playHistoryUpdateMode": "IMMEDIATE" }
        }"#;
    let root: serde_json::Value = serde_json::from_str(json).unwrap();
    assert!(is_android_config(&root));

    let config: AndroidConfigFile = serde_json::from_value(root).unwrap();
    assert_eq!(config.kind, CONFIG_FILE_KIND);
    assert_eq!(config.format_version, 1);
    assert_eq!(
        config.listen_together.as_ref().unwrap().worker_base_url,
        "https://lt.example"
    );
    assert_eq!(config.language.as_ref().unwrap().code, "zh");
    assert!(config
        .netease_auth
        .as_ref()
        .unwrap()
        .cookies
        .contains_key("MUSIC_U"));
    assert!(config.bili_auth.as_ref().unwrap().cookies.is_empty());
    assert!(config.git_hub_sync.is_some());
    assert_eq!(
        config.web_dav_sync.as_ref().unwrap().server_url,
        "https://dav.example"
    );

    let lt: ConfigListenTogether = config.listen_together.clone().unwrap().into();
    assert_eq!(lt.server_url, "https://lt.example");
    assert_eq!(lt.user_uuid, "abc");

    let mapped = map_android_auth(&config).unwrap();
    assert_eq!(mapped.replace, [true; 3]);
    let auth = mapped.state;
    assert!(auth.netease.is_some());
    assert!(auth.bilibili.is_none());
    assert!(auth.youtube.is_some());
    // 空值 Cookie 被过滤，Android 默认客户端参数需要保留
    let netease = &auth.netease.as_ref().unwrap().cookies;
    assert_eq!(netease.len(), 3);
    for (name, value) in [("MUSIC_U", "v1"), ("os", "pc"), ("appver", "8.10.35")] {
        assert!(netease.iter().any(|cookie| cookie.name == name
            && cookie.value == value
            && cookie.domain == "music.163.com"));
    }
    assert_eq!(
        auth.youtube.as_ref().unwrap().auth_user.as_deref(),
        Some("2")
    );
    // YouTube 会话 Cookie 要同时落在 youtube.com 与 google.com 上，播放和账号接口才都认
    let youtube = &auth.youtube.as_ref().unwrap().cookies;
    assert!(youtube
        .iter()
        .any(|c| c.name == "SAPISID" && c.domain == ".youtube.com"));
    assert!(youtube
        .iter()
        .any(|c| c.name == "SAPISID" && c.domain == ".google.com"));
}

#[test]
fn android_auth_merges_per_platform() {
    use super::merge_imported_auth;
    use neri_platform::auth::state::{AuthState, BiliAuth, CookieEntry, NeteaseAuth};
    let cookie = |value: &str| CookieEntry {
        name: "SESSDATA".into(),
        value: value.into(),
        domain: ".bilibili.com".into(),
    };
    let previous = AuthState {
        netease: Some(NeteaseAuth {
            cookies: vec![],
            user_id: Some(1),
            nickname: None,
            avatar_url: None,
        }),
        bilibili: Some(BiliAuth {
            cookies: vec![cookie("old")],
            mid: None,
            nickname: None,
            avatar_url: None,
        }),
        youtube: None,
    };
    let imported = AuthState {
        netease: None,
        bilibili: Some(BiliAuth {
            cookies: vec![cookie("new")],
            mid: None,
            nickname: None,
            avatar_url: None,
        }),
        youtube: None,
    };
    let merged = merge_imported_auth(
        &previous,
        super::ImportedAuth {
            state: imported,
            replace: [false, true, false],
        },
    );
    // 备份里没有的平台保留原登录，有的平台用备份覆盖
    assert_eq!(merged.netease.unwrap().user_id, Some(1));
    assert_eq!(merged.bilibili.unwrap().cookies[0].value, "new");
    assert!(merged.youtube.is_none());
}

#[test]
fn importing_a_youtube_session_hands_back_the_account_change_operation() {
    use neri_platform::auth::coordination::{AuthOperations, AuthPlatform};
    let mut operations = AuthOperations::default();
    let refresh = operations.current(AuthPlatform::Youtube);
    let netease = operations.current(AuthPlatform::Netease);

    // 只换网易云时没有 YouTube 换号收尾，YouTube 的在途保鲜也不作废
    assert!(super::begin_imported_auth_operations(&mut operations, [true, false, false]).is_none());
    assert!(operations.is_current(refresh));
    assert!(!operations.is_current(netease));

    // 换了 YouTube（含导入后变成未登录）就要和登录、登出一样重置闸门、清 WebView 会话
    let operation =
        super::begin_imported_auth_operations(&mut operations, [false, false, true]).unwrap();
    assert_eq!(operation.platform, AuthPlatform::Youtube);
    assert!(operations.is_current(operation));
    assert!(!operations.is_current(refresh));
}

#[test]
fn android_empty_auth_clears_only_the_present_platform() {
    let previous: AuthState = serde_json::from_value(serde_json::json!({
        "netease": {"cookies": [], "user_id": 123},
        "bilibili": {"cookies": [], "mid": 456},
        "youtube": {"cookies": [], "nickname": "previous"},
    }))
    .unwrap();
    for (section, replaced) in [("neteaseAuth", 0), ("biliAuth", 1), ("youTubeAuth", 2)] {
        for empty in [serde_json::json!({}), serde_json::json!({"cookies": {}})] {
            let config: super::AndroidConfigFile = serde_json::from_value(serde_json::json!({
                (section): empty,
            }))
            .unwrap();
            let imported = super::map_android_auth(&config).unwrap();
            let mut expected = [false; 3];
            expected[replaced] = true;
            assert_eq!(imported.replace, expected);
            let merged = super::merge_imported_auth(&previous, imported);
            assert_eq!(merged.netease.is_none(), replaced == 0);
            assert_eq!(merged.bilibili.is_none(), replaced == 1);
            assert_eq!(merged.youtube.is_none(), replaced == 2);
            if let Some(bilibili) = merged.bilibili {
                assert_eq!(bilibili.mid, Some(456));
            }
            if let Some(youtube) = merged.youtube {
                assert_eq!(youtube.nickname.as_deref(), Some("previous"));
            }
        }
    }
    assert!(super::map_android_auth(&super::AndroidConfigFile::default()).is_none());
}

#[test]
fn android_cookie_name_aliases_restore_authenticated_platforms() {
    for (netease, bilibili, youtube) in [
        ("music_u", "sessdata", "sapisid"),
        ("MuSiC_U", "SeSsDaTa", "__secure-1papisid"),
        ("MUSIC_U", "SESSDATA", "__SECURE-3PAPISID"),
    ] {
        let config = super::AndroidConfigFile {
            netease_auth: Some(super::AndroidCookieAuth {
                cookies: [(netease.into(), "fixture".into())].into_iter().collect(),
            }),
            bili_auth: Some(super::AndroidCookieAuth {
                cookies: [(bilibili.into(), "fixture".into())].into_iter().collect(),
            }),
            you_tube_auth: Some(super::AndroidYouTubeAuth {
                cookies: [(youtube.into(), "fixture".into())].into_iter().collect(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let imported = super::map_android_auth(&config).unwrap();
        assert_eq!(imported.replace, [true; 3]);
        assert!(imported.state.netease.unwrap().has_login(), "{netease}");
        assert!(imported.state.bilibili.unwrap().has_login(), "{bilibili}");
        assert!(imported.state.youtube.unwrap().has_login(), "{youtube}");
    }
    for name in ["sapisid", "__secure-1papisid", "__SECURE-3PAPISID"] {
        let config = super::AndroidConfigFile {
            you_tube_auth: Some(super::AndroidYouTubeAuth {
                cookie_header: format!("{name}=fixture"),
                ..Default::default()
            }),
            ..Default::default()
        };
        let imported = super::map_android_auth(&config).unwrap();
        assert!(
            imported.state.youtube.unwrap().has_login(),
            "header: {name}"
        );
    }
}

#[test]
fn android_youtube_visitor_cookies_do_not_replace_an_authenticated_session() {
    let previous = AuthState {
        youtube: Some(neri_platform::auth::state::YouTubeAuth {
            cookies: vec![neri_platform::auth::state::CookieEntry {
                name: "SAPISID".into(),
                value: "existing".into(),
                domain: ".youtube.com".into(),
            }],
            nickname: Some("existing account".into()),
            avatar_url: None,
            auth_user: Some("2".into()),
        }),
        ..Default::default()
    };
    for name in ["SID", "VISITOR_INFO1_LIVE", "PREF", "unknown_cookie"] {
        for header in [false, true] {
            let youtube = if header {
                super::AndroidYouTubeAuth {
                    cookie_header: format!("{name}=fixture"),
                    ..Default::default()
                }
            } else {
                super::AndroidYouTubeAuth {
                    cookies: [(name.into(), "fixture".into())].into_iter().collect(),
                    ..Default::default()
                }
            };
            let config = super::AndroidConfigFile {
                netease_auth: Some(super::AndroidCookieAuth {
                    cookies: Default::default(),
                }),
                you_tube_auth: Some(youtube),
                ..Default::default()
            };
            let imported = super::map_android_auth(&config).unwrap();
            assert_eq!(
                imported.replace,
                [true, false, false],
                "{name}, header: {header}"
            );
            assert!(imported.state.youtube.is_none());
            let merged = super::merge_imported_auth(&previous, imported);
            let youtube = merged.youtube.unwrap();
            assert!(youtube.has_login());
            assert_eq!(youtube.get_sapisid(), Some("existing"));
            assert_eq!(youtube.selected_auth_user(), Some("2"));
        }
    }
    let config = super::AndroidConfigFile {
        you_tube_auth: Some(super::AndroidYouTubeAuth::default()),
        ..Default::default()
    };
    let imported = super::map_android_auth(&config).unwrap();
    assert_eq!(imported.replace, [false, false, true]);
    assert!(super::merge_imported_auth(&previous, imported)
        .youtube
        .is_none());
}

#[test]
fn android_youtube_cookie_header_is_a_fallback_and_unknown_cookies_are_not_saved() {
    let config: super::AndroidConfigFile = serde_json::from_value(serde_json::json!({
        "neteaseAuth": {"cookies": {"MUSIC_U": "synthetic", "unknown_secret": "ignore"}},
        "biliAuth": {"cookies": {"SESSDATA": "synthetic", "unknown_secret": "ignore"}},
        "youTubeAuth": {"cookies": {}, "cookieHeader": "SAPISID=synthetic; unknown_secret=ignore"},
    }))
    .unwrap();
    let imported = super::map_android_auth(&config).unwrap();
    assert_eq!(imported.replace, [true; 3]);
    for cookies in [
        &imported.state.netease.unwrap().cookies,
        &imported.state.bilibili.unwrap().cookies,
        &imported.state.youtube.unwrap().cookies,
    ] {
        assert!(!cookies.is_empty());
        assert!(!cookies.iter().any(|cookie| cookie.name == "unknown_secret"));
    }

    let config: super::AndroidConfigFile = serde_json::from_value(serde_json::json!({
        "youTubeAuth": {"cookies": {"SAPISID": "map-value"}, "cookieHeader": "SAPISID=header-value"},
    })).unwrap();
    assert!(super::map_android_auth(&config)
        .unwrap()
        .state
        .youtube
        .unwrap()
        .cookies
        .iter()
        .all(|cookie| cookie.value == "map-value"));

    // Android 从非空 Cookie 表重新生成请求头，导入沿用同一优先级
    let config: super::AndroidConfigFile = serde_json::from_value(serde_json::json!({
        "youTubeAuth": {"cookies": {"SID": "visitor-map"}, "cookieHeader": "SAPISID=header-session"},
    })).unwrap();
    assert!(
        super::map_android_auth(&config).is_none(),
        "a non-empty map must not fall back to a different header session"
    );

    let cookies = [("MUSIC_U".into(), "synthetic; MUSIC_A=injected".into())]
        .into_iter()
        .collect();
    assert!(super::android_cookie_entries(&cookies, "netease").is_empty());
}

#[test]
fn android_youtube_account_index_is_validated_without_discarding_cookies() {
    for (value, expected) in [
        ("2", Some("2")),
        (" 1 ", Some("1")),
        ("-1", None),
        ("1\r\nInjected: value", None),
    ] {
        let config: super::AndroidConfigFile = serde_json::from_value(serde_json::json!({
            "youTubeAuth": {"cookies": {"SAPISID": "fixture"}, "xGoogAuthUser": value},
        }))
        .unwrap();
        let auth = super::map_android_auth(&config)
            .unwrap()
            .state
            .youtube
            .unwrap();
        assert!(auth.has_login());
        assert_eq!(auth.selected_auth_user(), expected);
    }
}

#[test]
fn android_unsupported_youtube_headers_do_not_fabricate_or_clear_login() {
    for (field, value) in [
        ("authorization", "SAPISIDHASH synthetic"),
        ("xGoogAuthUser", "2"),
        ("origin", "https://music.youtube.com"),
        ("userAgent", "Browser/1.0"),
    ] {
        let config: super::AndroidConfigFile = serde_json::from_value(serde_json::json!({
            "youTubeAuth": {(field): value},
        }))
        .unwrap();
        assert!(super::map_android_auth(&config).is_none(), "{field}");
    }
    let config: super::AndroidConfigFile =
        serde_json::from_value(serde_json::json!({"youTubeAuth": {}})).unwrap();
    let imported = super::map_android_auth(&config).unwrap();
    assert_eq!(imported.replace, [false, false, true]);
    assert!(imported.state.youtube.is_none());
}

#[test]
fn android_partial_settings_are_identified_without_booleans() {
    assert!(super::is_android_config(&serde_json::json!({
        "kind": CONFIG_FILE_KIND, "settings": {"strings": {"audio_quality": "lossless"}},
    })));
    assert!(!super::is_android_config(&serde_json::json!({
        "kind": CONFIG_FILE_KIND, "platform": "pc", "settings": {},
    })));
}

#[test]
fn desktop_config_omits_login_and_sync_credentials_unless_requested() {
    let config = super::DesktopConfigFile {
        kind: CONFIG_FILE_KIND.into(),
        format_version: CONFIG_FILE_VERSION,
        platform: "pc".into(),
        platform_name: "NeriPlayer Desktop".into(),
        exported_at: 1,
        settings: AppSettings::default(),
        listen_together: None,
        language: None,
        auth: None,
        github_sync: None,
        webdav_sync: None,
        sync_preferences: Some(ConfigSyncPreferences::default()),
    };
    let value = serde_json::to_value(config).unwrap();
    for section in ["auth", "githubSync", "webdavSync"] {
        assert!(value.get(section).is_none(), "{section}");
    }
    assert!(value.get("settings").is_some());
    assert!(value.get("syncPreferences").is_some());
}

#[test]
fn android_empty_sections_do_not_clobber_existing_config() {
    use super::{
        map_android_auth, map_android_github, map_android_language, map_android_listen_together,
        map_android_sync_preferences, map_android_webdav, AndroidConfigFile,
    };
    let json = r#"{
            "kind": "moe.ouom.neriplayer.config",
            "formatVersion": 1,
            "settings": { "booleans": {}, "floats": {}, "ints": {}, "longs": {}, "strings": {} },
            "listenTogether": { "workerBaseUrl": "", "userUuid": "", "nickname": "" },
            "language": { "code": "" },
            "gitHubSync": { "token": "", "repoOwner": "", "repoName": "", "autoSyncEnabled": true, "playHistoryUpdateMode": "", "dataSaverMode": true },
            "webDavSync": { "serverUrl": "", "basePath": "", "username": "", "password": "", "autoSyncEnabled": true },
            "syncPreferences": { "playHistoryUpdateMode": "" }
        }"#;
    let config: AndroidConfigFile =
        serde_json::from_value(serde_json::from_str(json).unwrap()).unwrap();
    assert!(map_android_listen_together(config.listen_together.clone()).is_none());
    assert!(map_android_language(config.language.clone()).is_none());
    assert!(map_android_github(config.git_hub_sync.clone()).is_none());
    assert!(map_android_webdav(config.web_dav_sync.clone()).is_none());
    assert!(map_android_sync_preferences(config.sync_preferences.clone()).is_none());
    assert!(map_android_auth(&config).is_none());
}

/// 从选文件到输完密码、确认的这段时间里，设置可能又保存过（例如改了首页布局）
fn settings_saved_while_importing() -> AppSettings {
    let mut current = AppSettings {
        media_cache_dir: "/music-cache".into(),
        theme_color: "green".into(),
        ..AppSettings::default()
    };
    current.home_layout.hidden = vec!["mine:recent".into()];
    current
}

#[test]
fn importing_an_android_config_keeps_settings_saved_meanwhile() {
    let android = super::AndroidTypedSettings {
        booleans: [("bypass_proxy".into(), true)].into_iter().collect(),
        ..Default::default()
    };
    let current = settings_saved_while_importing();
    let merged = super::apply_imported_settings(
        current.clone(),
        super::ImportedSettings::Android(android),
        Some(&super::ConfigLanguage { code: "ja".into() }),
        Some(&super::ConfigListenTogether {
            nickname: "neri".into(),
            ..Default::default()
        }),
    );

    assert!(merged.bypass_proxy);
    assert_eq!(merged.home_layout, current.home_layout);
    assert_eq!(merged.theme_color, "green");
    assert_eq!(merged.media_cache_dir, "/music-cache");
    assert_eq!(merged.locale, "ja");
    assert_eq!(merged.lt_nickname, "neri");
    // 备份里没有服务器地址时沿用本机的
    assert_eq!(merged.lt_server_url, current.lt_server_url);
}

#[test]
fn importing_a_desktop_config_replaces_everything_but_the_cache_folder() {
    let imported = AppSettings {
        media_cache_dir: "/elsewhere".into(),
        theme_color: "blue".into(),
        ..AppSettings::default()
    };
    let merged = super::apply_imported_settings(
        settings_saved_while_importing(),
        super::ImportedSettings::Full(Box::new(imported.clone())),
        None,
        None,
    );

    assert_eq!(merged.theme_color, "blue");
    assert_eq!(merged.home_layout, imported.home_layout);
    assert_eq!(merged.locale, imported.locale);
    assert_eq!(merged.media_cache_dir, "/music-cache");
}

/// 回归：新密码写不进凭据存储时仍保存了新服务器地址，下次同步把旧密码发给新服务器
#[test]
fn a_new_server_is_never_saved_next_to_the_previous_password() {
    use super::config_store::replace_secret;
    use std::cell::RefCell;

    let attempt = |stored: Option<&str>, value: &str, writable: bool, deletable: bool| {
        let secret = RefCell::new(stored.map(str::to_string));
        let result = replace_secret(
            value,
            || Ok(secret.borrow().clone()),
            |value| {
                if writable {
                    *secret.borrow_mut() = Some(value.into());
                }
                writable
            },
            || {
                if deletable {
                    secret.borrow_mut().take();
                }
                deletable
            },
        );
        (result.is_ok(), secret.into_inner())
    };

    assert_eq!(
        attempt(Some("old"), "new", true, true),
        (true, Some("new".into()))
    );
    // 写不进去就整个放弃，原来的连接照常可用
    for deletable in [true, false] {
        assert_eq!(
            attempt(Some("old"), "new", false, deletable),
            (false, Some("old".into()))
        );
    }
    assert_eq!(attempt(None, "new", false, true), (false, None));
    // 只更新同步时间时凭据没变，写入失败不能把它删掉
    assert_eq!(
        attempt(Some("same"), "same", false, true),
        (true, Some("same".into()))
    );
    assert_eq!(attempt(Some("old"), "", true, true), (true, None));
    assert_eq!(attempt(None, "", true, false), (true, None));
    assert_eq!(
        attempt(Some("old"), "", true, false),
        (false, Some("old".into()))
    );
}

/// 回归：新密码存好了、连接信息却没写进磁盘，重启后旧地址会配上新密码
#[test]
fn a_connection_is_replaced_completely_or_not_at_all() {
    use super::config_store::save_connection;
    use neri_common::error::AppError;
    use std::cell::{Cell, RefCell};

    struct Outcome {
        saved: bool,
        secret: String,
        config_restored: bool,
    }
    let attempt = |value: &str, disconnecting: bool, secret_ok: bool, config_ok: bool| {
        let secret = RefCell::new("old".to_string());
        let restored = Cell::new(false);
        let result = save_connection(
            value,
            disconnecting,
            Some("old".into()),
            |value| {
                if !secret_ok {
                    return Err(AppError::Other("secret store".into()));
                }
                *secret.borrow_mut() = value.into();
                Ok(())
            },
            || match config_ok {
                true => Ok(()),
                false => Err(AppError::Other("disk full".into())),
            },
            || restored.set(true),
        );
        Outcome {
            saved: result.is_ok(),
            secret: secret.into_inner(),
            config_restored: restored.get(),
        }
    };

    let changed = attempt("new", false, true, true);
    assert!(changed.saved && changed.secret == "new" && !changed.config_restored);

    let disk_full = attempt("new", false, true, false);
    assert!(!disk_full.saved && disk_full.secret == "old" && disk_full.config_restored);

    // 验证新账号的 Token 时还没选仓库，凭据没换成也不能把账号换掉
    assert!(!attempt("new", false, false, true).saved);

    // 同步完成后更新时间、断开连接：写盘失败照旧只记日志
    let unchanged = attempt("old", false, true, false);
    assert!(unchanged.saved && !unchanged.config_restored);
    assert!(attempt("", true, false, true).saved);
    assert!(attempt("", true, true, false).saved);
}

fn imported_playlist(
    id: &str,
    name: &str,
    modified_at: i64,
) -> neri_model::sync::models::SyncPlaylist {
    neri_model::sync::models::SyncPlaylist {
        id: id.into(),
        name: name.into(),
        songs: Vec::new(),
        created_at: 1,
        modified_at,
        is_deleted: false,
        song_order_version: 1,
    }
}

/// 回归：备份里两个同名歌单按名字先后覆盖同一项，导入后只剩一个
#[test]
fn importing_playlists_that_share_a_name_keeps_all_of_them() {
    use super::playlists::merge_imported_playlists;
    let summary = |playlists: &[neri_model::sync::models::SyncPlaylist]| {
        playlists
            .iter()
            .map(|playlist| (playlist.id.clone(), playlist.modified_at))
            .collect::<Vec<_>>()
    };
    let pair = |id: &str, modified_at| (id.to_string(), modified_at);

    let mut fresh = Vec::new();
    merge_imported_playlists(
        &mut fresh,
        vec![
            imported_playlist("10", "Mix", 5),
            imported_playlist("11", "Mix", 6),
        ],
        0,
    );
    assert_eq!(summary(&fresh), [pair("10", 5), pair("11", 6)]);

    // 本地已有其中一个：按 id 归位，另一个同名的不能把它顶掉
    let mut existing = vec![
        imported_playlist("11", "Mix", 1),
        imported_playlist("2", "Local", 1),
    ];
    merge_imported_playlists(
        &mut existing,
        vec![
            imported_playlist("10", "Mix", 5),
            imported_playlist("11", "Mix", 6),
        ],
        0,
    );
    assert_eq!(
        summary(&existing),
        [pair("11", 6), pair("2", 1), pair("10", 5)]
    );

    // 名字对得上、id 不同（另一台设备建的）仍取代本地那一个，并说明取代了谁：
    // 不说明的话回写时找不到原歌单，里面的本地文件会丢
    let mut renamed = vec![imported_playlist("2", "Mix", 1)];
    let mut deleted = imported_playlist("3", "Mix", 9);
    deleted.is_deleted = true;
    let replaced = merge_imported_playlists(
        &mut renamed,
        vec![deleted, imported_playlist("10", "Mix", 5)],
        0,
    );
    assert_eq!(summary(&renamed), [pair("10", 5)]);
    assert_eq!(
        replaced.into_iter().collect::<Vec<_>>(),
        [("10".to_string(), "2".to_string())]
    );

    // 系统歌单只认 id：旧备份的负数 id 归到固定的那个，同名的普通歌单不能把它取代掉
    let mut system = vec![imported_playlist("-1001", "Liked Songs", 1)];
    let replaced = merge_imported_playlists(
        &mut system,
        vec![
            imported_playlist("42", "Liked Songs", 5),
            imported_playlist("-7", "我喜欢的音乐", 6),
        ],
        0,
    );
    assert_eq!(summary(&system), [pair("-1001", 6), pair("42", 5)]);
    assert!(replaced.is_empty());
    let mut ordinary = vec![imported_playlist("42", "Liked Songs", 5)];
    merge_imported_playlists(
        &mut ordinary,
        vec![imported_playlist("-1001", "Liked Songs", 6)],
        0,
    );
    assert_eq!(summary(&ordinary), [pair("42", 5), pair("-1001", 6)]);
}

/// 回归：旧备份里的歌没有成员令牌，导入后删掉一首，云端带令牌的那份下次同步又把它带回来
#[test]
fn songs_from_an_old_backup_keep_their_known_memberships() {
    use super::playlists::merge_imported_playlists;
    use neri_library::sync::merge::{three_way_merge, SyncBase};
    use neri_model::sync::models::{SyncCausalToken, SyncData, SyncPlaylistSongDeletion, SyncSong};

    let song = |id: &str, tokens: &[i64]| SyncSong {
        id: id.into(),
        album: "netease".into(),
        added_at: 5,
        sync_membership_tokens: tokens
            .iter()
            .map(|counter| SyncCausalToken {
                device_id: "phone".into(),
                counter: *counter,
            })
            .collect(),
        ..Default::default()
    };
    let playlist = |id: &str, songs| neri_model::sync::models::SyncPlaylist {
        songs,
        ..imported_playlist(id, "Mix", 50)
    };
    let known = || vec![song("1", &[1]), song("2", &[2])];
    // 旧版 Android 备份的样子：没有 syncMembershipTokens 这一项
    let backup: Vec<SyncSong> = serde_json::from_value(serde_json::json!([
        {"id": 1, "name": "", "artist": "", "album": "netease", "albumId": 0, "durationMs": 1, "coverUrl": null, "addedAt": 5},
        {"id": 2, "name": "", "artist": "", "album": "netease", "albumId": 0, "durationMs": 1, "coverUrl": null, "addedAt": 4},
        {"id": 3, "name": "", "artist": "", "album": "netease", "albumId": 0, "durationMs": 1, "coverUrl": null, "addedAt": 3}
    ]))
    .unwrap();
    let mut local = vec![playlist("10", known())];
    merge_imported_playlists(&mut local, vec![playlist("10", backup.clone())], 0);
    let tokens = |songs: &[SyncSong]| -> Vec<Vec<i64>> {
        songs
            .iter()
            .map(|song| {
                song.sync_membership_tokens
                    .iter()
                    .map(|it| it.counter)
                    .collect()
            })
            .collect()
    };
    assert_eq!(tokens(&local[0].songs), [vec![1], vec![2], vec![]]);

    // 备份之后删掉又加回来过：现在的令牌也要留着，否则再删时只收回备份里那个旧的
    let mut readded = vec![playlist("10", vec![song("1", &[7])])];
    merge_imported_playlists(&mut readded, vec![playlist("10", vec![song("1", &[1])])], 0);
    assert_eq!(tokens(&readded[0].songs), [vec![1, 7]]);

    let removed = local[0].songs.remove(0);
    let edited = SyncData {
        playlists: local,
        playlist_song_deletions: vec![SyncPlaylistSongDeletion {
            playlist_id: "10".into(),
            song_id: removed.id,
            album: removed.album,
            deleted_at: 60,
            device_id: "desktop".into(),
            removed_membership_tokens: removed.sync_membership_tokens,
            ..Default::default()
        }],
        ..Default::default()
    };
    let cloud = SyncData {
        playlists: vec![playlist("10", known())],
        ..Default::default()
    };
    let merged = three_way_merge(&edited, &cloud, 40, &SyncBase::default());
    let ids: Vec<_> = merged.playlists[0]
        .songs
        .iter()
        .map(|it| it.id.as_str())
        .collect();
    assert_eq!(ids, ["2", "3"]);

    // 按名字取代了另一个歌单时，那些令牌属于别的歌单，不能带过来
    let mut other = vec![playlist("11", known())];
    merge_imported_playlists(&mut other, vec![playlist("10", backup)], 0);
    assert_eq!(tokens(&other[0].songs), [vec![0_i64; 0], vec![], vec![]]);
}

/// 回归：备份里的歌后来删过，恢复后本机看得到，下次同步又被那条删除记录删掉
#[test]
fn restoring_a_deleted_song_from_a_backup_survives_the_next_sync() {
    use super::playlists::{members, merge_imported_playlists, renew_deleted_memberships};
    use neri_library::sync::merge::{three_way_merge, SyncBase};
    use neri_model::sync::models::{SyncCausalToken, SyncData, SyncPlaylistSongDeletion, SyncSong};

    let token = |device: &str, counter| SyncCausalToken {
        device_id: device.into(),
        counter,
    };
    let song = |id: &str, tokens| SyncSong {
        id: id.into(),
        album: "netease".into(),
        added_at: 5,
        sync_membership_tokens: tokens,
        ..Default::default()
    };
    let deletion = |id: &str, tokens| SyncPlaylistSongDeletion {
        playlist_id: "10".into(),
        song_id: id.into(),
        album: "netease".into(),
        deleted_at: 60,
        device_id: "phone".into(),
        removed_membership_tokens: tokens,
        ..Default::default()
    };
    let synced = SyncData {
        playlists: vec![imported_playlist("10", "Mix", 60)],
        playlist_song_deletions: vec![
            deletion("1", vec![token("phone", 1)]),
            deletion("2", vec![]),
        ],
        ..Default::default()
    };
    let mut local = synced.clone();
    // 没删过的 3 一直在，4 是别的设备删的，这边还没同步过来
    local.playlists[0].songs = vec![song("3", vec![token("phone", 3)])];
    let backup = neri_model::sync::models::SyncPlaylist {
        songs: vec![
            song("1", vec![token("phone", 1)]),
            song("2", vec![]),
            song("3", vec![token("phone", 3)]),
            song("4", vec![token("phone", 4)]),
            song("5", vec![]),
        ],
        ..imported_playlist("10", "Mix", 50)
    };
    let before = members(&local.playlists);
    merge_imported_playlists(&mut local.playlists, vec![backup], 0);
    renew_deleted_memberships(&mut local, &before, |count| {
        Ok((1..=count as i64)
            .map(|counter| token("desktop", counter))
            .collect())
    })
    .unwrap();
    let songs = &local.playlists[0].songs;
    assert_eq!(songs[0].sync_membership_tokens, [token("desktop", 1)]);
    assert_eq!(songs[1].sync_membership_tokens, [token("desktop", 2)]);
    // 没删过的歌还是原来那次加入
    assert_eq!(songs[2].sync_membership_tokens, [token("phone", 3)]);
    // 本机没见过它的删除记录，备份里的标识也留着
    assert_eq!(
        songs[3].sync_membership_tokens,
        [token("desktop", 3), token("phone", 4)]
    );
    assert_eq!(songs[4].sync_membership_tokens, [token("desktop", 4)]);

    let mut synced = synced;
    synced.playlists[0].songs = vec![song("3", vec![token("phone", 3)])];
    let late = deletion("4", vec![token("phone", 4)]);
    synced.playlist_song_deletions.push(late);
    synced.playlist_song_deletions.push(deletion("5", vec![]));
    let merged = three_way_merge(&local, &synced, 70, &SyncBase::default());
    let ids: Vec<_> = merged.playlists[0]
        .songs
        .iter()
        .map(|it| it.id.as_str())
        .collect();
    assert_eq!(ids, ["1", "2", "3", "4", "5"]);
}

/// 回归：新设备先恢复备份再连接同步，手机上删过的歌单又被删掉
#[test]
fn a_playlist_restored_on_a_new_device_survives_an_older_deletion() {
    use super::playlists::merge_imported_playlists;
    use neri_library::sync::merge::{three_way_merge, SyncBase};
    use neri_model::sync::models::SyncData;

    let mut local = SyncData::default();
    let backup = imported_playlist("10", "Mix", 50);
    merge_imported_playlists(&mut local.playlists, vec![backup], 80);
    let mut synced = SyncData {
        playlists: vec![imported_playlist("10", "Mix", 60)],
        ..Default::default()
    };
    synced.playlists[0].is_deleted = true;
    let merged = three_way_merge(&local, &synced, 90, &SyncBase::default());
    assert!(!merged.playlists[0].is_deleted);
}

/// 回归：导入旧备份会把歌单版本改小，删除记录比备份新时，恢复的歌单下次同步又被删掉
#[test]
fn an_imported_playlist_is_newer_than_every_version_seen_here() {
    use super::playlists::{merge_desktop_playlists, merge_imported_playlists};
    use neri_library::library::playlist::{Playlist, PlaylistStore};

    let mut deleted = imported_playlist("12", "", 70);
    deleted.is_deleted = true;
    let mut local = vec![
        imported_playlist("10", "Mix", 50),
        imported_playlist("11", "Road", 60),
        deleted,
    ];
    merge_imported_playlists(
        &mut local,
        vec![
            imported_playlist("10", "Mix", 5),
            imported_playlist("21", "Road", 6),
            imported_playlist("12", "Old", 7),
            imported_playlist("13", "New", 8),
        ],
        0,
    );
    let versions: Vec<_> = local
        .iter()
        .filter(|playlist| !playlist.is_deleted)
        .map(|playlist| (playlist.id.as_str(), playlist.modified_at))
        .collect();
    assert_eq!(versions, [("10", 51), ("21", 61), ("12", 71), ("13", 8)]);

    let mut store = PlaylistStore::default();
    store.record_playlist_deletion(5, 90);
    let restored = Playlist {
        id: 5,
        name: "Old".into(),
        tracks: Vec::new(),
        modified_at: 9,
    };
    assert!(merge_desktop_playlists(&mut store, vec![restored], 0));
    assert_eq!(store.playlists[0].modified_at, 91);
    assert!(store.deleted_playlist_ids.is_empty());
}
