//! 同步配置的持久化：配置文件与凭据存储读写。
//! 凭据读不出来时读取返回错误，调用方不会拿着空凭据再保存一遍，把原来的删掉

use super::*;

/// 启动时迁移旧版同步凭据，避免只有打开设置页后才清理明文
pub fn initialize_secure_storage(app: &AppHandle) {
    if let Err(error) = load_github_config(app) {
        log::error!(target: "sync", "GitHub sync config is unreadable: {error}");
    }
    if let Err(error) = load_webdav_config(app) {
        log::error!(target: "sync", "WebDAV sync config is unreadable: {error}");
    }
}

/// 配置文件里的某一项；没有或格式不对时为默认值，文件读不出来时返回错误
fn stored_config<T: serde::de::DeserializeOwned>(
    app: &AppHandle,
    key: &str,
) -> AppResult<Option<T>> {
    Ok(store::json_store(app, SYNC_STORE)?
        .get(key)?
        .and_then(|value| serde_json::from_value(value).ok()))
}

fn save_config(app: &AppHandle, key: &str, value: Value) {
    let saved = store::json_store(app, SYNC_STORE).and_then(|store| Ok(store.set(key, value)?));
    if let Err(error) = saved {
        log::error!(target: "sync", "saving {key} failed: {error}");
    }
}

pub(super) fn load_github_config(app: &AppHandle) -> AppResult<GitHubSyncConfig> {
    with_sync_config(|| load_github_config_unlocked(app))
}

/// 不含 Token 的 GitHub 配置：重新填写 Token 时旧的读不出来也能继续
pub(super) fn load_github_settings_unlocked(app: &AppHandle) -> AppResult<GitHubSyncConfig> {
    let mut config = stored_github_config(app)?;
    config.token.clear();
    Ok(config)
}

/// 旧版配置文件可能还带着明文 Token
fn stored_github_config(app: &AppHandle) -> AppResult<GitHubSyncConfig> {
    let mut config: GitHubSyncConfig = stored_config(app, GITHUB_CONFIG_KEY)?.unwrap_or_default();
    config.history_update_mode = normalize_history_update_mode(&config.history_update_mode);
    Ok(config)
}

pub(super) fn load_github_config_unlocked(app: &AppHandle) -> AppResult<GitHubSyncConfig> {
    let mut config = stored_github_config(app)?;
    let legacy_token = std::mem::take(&mut config.token);

    if let Some(token) = security::get_secret(security::GITHUB_TOKEN_KEY)? {
        config.token = token;
        if !legacy_token.is_empty() {
            save_github_config_unlocked(app, &config);
        }
        return Ok(config);
    }

    if legacy_token.is_empty() {
        return Ok(config);
    }

    if security::set_secret(security::GITHUB_TOKEN_KEY, &legacy_token) {
        config.token = legacy_token;
        save_github_config_unlocked(app, &config);
    } else {
        // 安全存储不可用时清除旧明文，不让凭据继续留在配置文件
        log::error!(target: "sync", "旧版 GitHub Token 迁移到凭据存储失败，已清除明文凭据");
        config.token.clear();
        save_github_config_unlocked(app, &config);
    }
    Ok(config)
}

pub(super) fn save_github_config_unlocked(app: &AppHandle, config: &GitHubSyncConfig) {
    if config.token.is_empty() {
        let _ = security::delete_secret(security::GITHUB_TOKEN_KEY);
    } else if !security::set_secret(security::GITHUB_TOKEN_KEY, &config.token) {
        log::error!(target: "sync", "凭据存储不可用，GitHub Token 未持久化");
    }

    save_config(app, GITHUB_CONFIG_KEY, github_config_store_value(config));
}

pub(super) fn load_webdav_config(app: &AppHandle) -> AppResult<WebDavSyncConfig> {
    with_sync_config(|| load_webdav_config_unlocked(app))
}

/// 不含密码的 WebDAV 配置，用途与 `load_github_settings_unlocked` 相同
pub(super) fn load_webdav_settings_unlocked(app: &AppHandle) -> AppResult<WebDavSyncConfig> {
    let mut config: WebDavSyncConfig = stored_config(app, WEBDAV_CONFIG_KEY)?.unwrap_or_default();
    config.password.clear();
    Ok(config)
}

pub(super) fn load_webdav_config_unlocked(app: &AppHandle) -> AppResult<WebDavSyncConfig> {
    let mut config: WebDavSyncConfig = stored_config(app, WEBDAV_CONFIG_KEY)?.unwrap_or_default();
    let legacy_password = std::mem::take(&mut config.password);

    if let Some(password) = security::get_secret(security::WEBDAV_PASSWORD_KEY)? {
        config.password = password;
        if !legacy_password.is_empty() {
            save_webdav_config_unlocked(app, &config);
        }
        return Ok(config);
    }

    if legacy_password.is_empty() {
        return Ok(config);
    }

    if security::set_secret(security::WEBDAV_PASSWORD_KEY, &legacy_password) {
        config.password = legacy_password;
        save_webdav_config_unlocked(app, &config);
    } else {
        // 安全存储不可用时清除旧明文，不让凭据继续留在配置文件
        log::error!(target: "sync", "旧版 WebDAV 密码迁移到凭据存储失败，已清除明文凭据");
        config.password.clear();
        save_webdav_config_unlocked(app, &config);
    }
    Ok(config)
}

pub(super) fn save_webdav_config_unlocked(app: &AppHandle, config: &WebDavSyncConfig) {
    if config.password.is_empty() {
        let _ = security::delete_secret(security::WEBDAV_PASSWORD_KEY);
    } else if !security::set_secret(security::WEBDAV_PASSWORD_KEY, &config.password) {
        log::error!(target: "sync", "凭据存储不可用，WebDAV 密码未持久化");
    }

    save_config(app, WEBDAV_CONFIG_KEY, webdav_config_store_value(config));
}

pub(super) fn load_sync_preferences(app: &AppHandle) -> AppResult<SyncPreferencesConfig> {
    with_sync_config(|| load_sync_preferences_unlocked(app))
}

pub(super) fn load_sync_preferences_unlocked(app: &AppHandle) -> AppResult<SyncPreferencesConfig> {
    let stored: Option<SyncPreferencesConfig> = stored_config(app, SYNC_PREFERENCES_KEY)?;
    let has_stored = stored.is_some();

    let mut config = match stored {
        Some(config) => config,
        // 旧版本把频率放在 GitHub 配置中，首次读取时迁移到全局偏好
        None => SyncPreferencesConfig {
            history_update_mode: load_github_settings_unlocked(app)?.history_update_mode,
        },
    };
    config.history_update_mode = normalize_history_update_mode(&config.history_update_mode);
    if !has_stored {
        save_sync_preferences_unlocked(app, &config);
    }
    Ok(config)
}

pub(super) fn save_sync_preferences_unlocked(app: &AppHandle, config: &SyncPreferencesConfig) {
    save_config(
        app,
        SYNC_PREFERENCES_KEY,
        sync_preferences_store_value(config),
    );
}

pub(super) fn github_config_store_value(config: &GitHubSyncConfig) -> Value {
    serde_json::json!({
        "owner": config.owner,
        "repo": config.repo,
        "lastRemoteSha": config.last_remote_sha,
        "lastSyncTime": config.last_sync_time,
        "autoSync": config.auto_sync,
        "dataSaver": config.data_saver,
        "silentFailures": config.silent_failures,
        "historyUpdateMode": normalize_history_update_mode(&config.history_update_mode),
    })
}

pub(super) fn sync_preferences_store_value(config: &SyncPreferencesConfig) -> Value {
    serde_json::json!({
        "historyUpdateMode": normalize_history_update_mode(&config.history_update_mode),
    })
}

pub(super) fn webdav_config_store_value(config: &WebDavSyncConfig) -> Value {
    serde_json::json!({
        "serverUrl": config.server_url,
        "username": config.username,
        "basePath": config.base_path,
        "lastRemoteFingerprint": config.last_remote_fingerprint,
        "lastSyncTime": config.last_sync_time,
        "autoSync": config.auto_sync,
    })
}
