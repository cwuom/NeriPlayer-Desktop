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

/// 把存着的同步凭据换成 `value`（空串为删除）。换不成时旧凭据原样留着并返回错误，调用方不能再保存新的连接信息：
/// 旧密码配上新服务器地址，下次同步就会把它发给另一台服务器
pub(super) fn replace_secret(
    value: &str,
    read: impl FnOnce() -> std::io::Result<Option<String>>,
    write: impl FnOnce(&str) -> bool,
    delete: impl FnOnce() -> bool,
) -> AppResult<()> {
    if !value.is_empty() && write(value) {
        return Ok(());
    }
    // 只是更新同步时间之类的保存，存着的本来就是这份凭据
    if read().is_ok_and(|stored| stored.as_deref().unwrap_or_default() == value) {
        return Ok(());
    }
    if value.is_empty() && delete() {
        return Ok(());
    }
    Err(AppError::Other(
        "The sync credential could not be stored; the previous connection was kept".into(),
    ))
}

fn save_secret(key: &str, value: &str) -> AppResult<()> {
    replace_secret(
        value,
        || security::get_secret(key),
        |value| security::set_secret(key, value),
        || security::delete_secret(key),
    )
}

/// 凭据与连接信息分两处存放，换连接时要么都换成新的，要么都留着旧的。
/// 断开连接时凭据清不掉也要让连接信息清空
pub(super) fn save_connection(
    secret: &str,
    disconnecting: bool,
    previous_secret: Option<String>,
    mut replace_secret: impl FnMut(&str) -> AppResult<()>,
    save_config: impl FnOnce() -> AppResult<()>,
    restore_config: impl FnOnce(),
) -> AppResult<()> {
    let replaced = replace_secret(secret);
    if !disconnecting {
        replaced?;
    }
    let Err(error) = save_config() else {
        return Ok(());
    };
    // 凭据没变（只更新同步时间等）或正在断开：内存里已是新值，随下一次写入补上
    if secret.is_empty() || previous_secret.as_deref() == Some(secret) {
        log::error!(target: "sync", "saving the sync config failed: {error}");
        return Ok(());
    }
    restore_config();
    if let Err(error) = replace_secret(previous_secret.as_deref().unwrap_or_default()) {
        log::error!(target: "sync", "the previous sync credential was not restored: {error}");
    }
    Err(error)
}

fn persist_connection(
    app: &AppHandle,
    (secret_key, secret): (&str, &str),
    (config_key, config): (&str, Value),
    connected: bool,
) -> AppResult<()> {
    let store = store::json_store(app, SYNC_STORE)?;
    let previous_config = store.get(config_key)?;
    save_connection(
        secret,
        secret.is_empty() && !connected,
        security::get_secret(secret_key).ok().flatten(),
        |value| save_secret(secret_key, value),
        || Ok(store.set(config_key, config)?),
        || {
            let _ = match previous_config {
                Some(previous) => store.set(config_key, previous),
                None => store.remove(config_key),
            };
        },
    )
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
            save_github_config_unlocked(app, &config)?;
        }
        return Ok(config);
    }

    if legacy_token.is_empty() {
        return Ok(config);
    }

    if security::set_secret(security::GITHUB_TOKEN_KEY, &legacy_token) {
        config.token = legacy_token;
        save_github_config_unlocked(app, &config)?;
    } else {
        // 安全存储不可用时清除旧明文，不让凭据继续留在配置文件
        log::error!(target: "sync", "旧版 GitHub Token 迁移到凭据存储失败，已清除明文凭据");
        config.token.clear();
        save_github_config_unlocked(app, &config)?;
    }
    Ok(config)
}

pub(super) fn save_github_config_unlocked(
    app: &AppHandle,
    config: &GitHubSyncConfig,
) -> AppResult<()> {
    persist_connection(
        app,
        (security::GITHUB_TOKEN_KEY, &config.token),
        (GITHUB_CONFIG_KEY, github_config_store_value(config)),
        !config.repo.is_empty(),
    )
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
            save_webdav_config_unlocked(app, &config)?;
        }
        return Ok(config);
    }

    if legacy_password.is_empty() {
        return Ok(config);
    }

    if security::set_secret(security::WEBDAV_PASSWORD_KEY, &legacy_password) {
        config.password = legacy_password;
        save_webdav_config_unlocked(app, &config)?;
    } else {
        // 安全存储不可用时清除旧明文，不让凭据继续留在配置文件
        log::error!(target: "sync", "旧版 WebDAV 密码迁移到凭据存储失败，已清除明文凭据");
        config.password.clear();
        save_webdav_config_unlocked(app, &config)?;
    }
    Ok(config)
}

pub(super) fn save_webdav_config_unlocked(
    app: &AppHandle,
    config: &WebDavSyncConfig,
) -> AppResult<()> {
    persist_connection(
        app,
        (security::WEBDAV_PASSWORD_KEY, &config.password),
        (WEBDAV_CONFIG_KEY, webdav_config_store_value(config)),
        !config.server_url.is_empty(),
    )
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
