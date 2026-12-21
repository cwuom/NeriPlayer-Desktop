// Cookie 持久化：Release 使用系统钥匙串，Debug 使用随机路径明文文件
// tauri-plugin-store 仅负责旧数据迁移；Jar 操作在 neri_platform::auth::cookie_jar
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use neri_common::security::{self, AUTH_PENDING_KEY, AUTH_STATE_KEY};
use neri_platform::auth::state::AuthState;
use tauri::AppHandle;
use tauri_plugin_store::StoreExt;

const STORE_FILE: &str = "auth.json";
const STORE_KEY: &str = "auth_state";
const STARTUP_READS: u32 = 4;
const STARTUP_READ_RETRY: Duration = Duration::from_millis(100);

static AUTH_STORE: AuthStore<SystemSecrets> = AuthStore {
    secrets: SystemSecrets,
    unmerged: AtomicBool::new(false),
};

/// 持久化 AuthState
pub fn save_auth(app: &AppHandle, auth: &AuthState) {
    if !AUTH_STORE.save(auth) {
        // 写入失败通常是磁盘或钥匙串的瞬时问题，删除旧密文或迁移源会把
        // 原本可恢复的登录直接变成永久登出，保留它们供下次启动重试
        log::error!(target: "auth", "登录凭据存储不可用，已保留现有凭据等待重试");
        return;
    }
    if !AUTH_STORE.is_unmerged() {
        clear_legacy_auth(app);
    }
}

/// 启动时恢复 AuthState，并迁移旧版明文数据
pub fn load_auth(app: &AppHandle) -> AuthState {
    if let Some(auth) = AUTH_STORE.load() {
        if !AUTH_STORE.is_unmerged() {
            clear_legacy_auth(app);
        }
        return auth;
    }

    let legacy = load_legacy_auth(app);
    if !has_any_auth(&legacy) || AUTH_STORE.save(&legacy) {
        clear_legacy_auth(app);
        return legacy;
    }

    // 目标存储瞬时不可用（如磁盘满）时销毁有效旧凭据会造成不可恢复的掉登录:
    // 保留明文供下次启动重试迁移（代价: 一个启动周期的明文暴露窗口）, 本次先用起来（AU-12）
    log::error!(target: "auth", "旧版登录凭据迁移失败，暂保留明文等待下次启动重试");
    legacy
}

/// 启动时没读出来的登录凭据重新可读后并回 `auth`，返回补回来的平台
pub fn recover_auth(auth: &mut AuthState) -> AuthState {
    AUTH_STORE.recover(auth)
}

/// 删除所有持久化登录凭据，包括旧版明文数据
pub fn delete_persisted_auth(app: &AppHandle) -> bool {
    let deleted = AUTH_STORE.delete_all();
    clear_legacy_auth(app);
    deleted
}

/// 凭据存取；测试换成内存实现，单测不碰真实凭据
trait SecretStore {
    fn get(&self, key: &str) -> io::Result<Option<String>>;
    fn set(&self, key: &str, value: &str) -> bool;
    fn delete(&self, key: &str) -> bool;
}

struct SystemSecrets;

impl SecretStore for SystemSecrets {
    fn get(&self, key: &str) -> io::Result<Option<String>> {
        security::get_secret(key)
    }

    fn set(&self, key: &str, value: &str) -> bool {
        security::set_secret(key, value)
    }

    fn delete(&self, key: &str) -> bool {
        security::delete_secret(key)
    }
}

struct AuthStore<S> {
    secrets: S,
    /// 原凭据读不出来（权限、磁盘、机器标识），内存里的登录态不完整：原文件既不覆盖也不删除，
    /// 这期间的登录另存一份，等原文件读得出来再合并
    unmerged: AtomicBool,
}

impl<S: SecretStore> AuthStore<S> {
    fn is_unmerged(&self) -> bool {
        self.unmerged.load(Ordering::Acquire)
    }

    /// 从没存过登录时返回 None
    fn load(&self) -> Option<AuthState> {
        let stored = self.read_at_startup();
        let pending = self.read(AUTH_PENDING_KEY).unwrap_or_else(|error| {
            log::error!(target: "auth", "pending logins are unreadable: {error}");
            None
        });
        let stored = match stored {
            Ok(stored) => stored,
            Err(error) => {
                log::error!(target: "auth", "stored logins are unreadable, keeping them for a later retry: {error}");
                self.unmerged.store(true, Ordering::Release);
                return Some(pending.unwrap_or_default());
            }
        };
        let Some(mut auth) = pending else {
            return stored;
        };
        self.merge(&mut auth, stored);
        Some(auth)
    }

    fn save(&self, auth: &AuthState) -> bool {
        let key = if self.is_unmerged() {
            AUTH_PENDING_KEY
        } else {
            AUTH_STATE_KEY
        };
        if has_any_auth(auth) {
            self.write(key, auth)
        } else {
            self.secrets.delete(key)
        }
    }

    fn recover(&self, auth: &mut AuthState) -> AuthState {
        if !self.is_unmerged() {
            return AuthState::default();
        }
        match self.read(AUTH_STATE_KEY) {
            Ok(stored) => self.merge(auth, stored),
            Err(_) => AuthState::default(),
        }
    }

    /// 写回失败就保持未合并，另存的那份还在，下次再试
    fn merge(&self, auth: &mut AuthState, stored: Option<AuthState>) -> AuthState {
        let restored = fill_missing_logins(auth, stored.unwrap_or_default());
        let merged = !has_any_auth(auth) || self.write(AUTH_STATE_KEY, auth);
        self.unmerged.store(!merged, Ordering::Release);
        if merged {
            self.secrets.delete(AUTH_PENDING_KEY);
        }
        restored
    }

    fn delete_all(&self) -> bool {
        let deleted = self.secrets.delete(AUTH_STATE_KEY) && self.secrets.delete(AUTH_PENDING_KEY);
        if deleted {
            self.unmerged.store(false, Ordering::Release);
        }
        deleted
    }

    /// 启动时文件可能正被杀毒或备份软件占用，稍等再试；内容解不开时重试没有意义
    fn read_at_startup(&self) -> io::Result<Option<AuthState>> {
        for _ in 1..STARTUP_READS {
            match self.read(AUTH_STATE_KEY) {
                Err(error) if error.kind() != io::ErrorKind::InvalidData => {
                    std::thread::sleep(STARTUP_READ_RETRY);
                }
                result => return result,
            }
        }
        self.read(AUTH_STATE_KEY)
    }

    fn read(&self, key: &str) -> io::Result<Option<AuthState>> {
        let Some(serialized) = self.secrets.get(key)? else {
            return Ok(None);
        };
        // serde 的错误文本会带出 Cookie 片段，不能进日志
        serde_json::from_str(&serialized).map(Some).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "stored logins have an unknown format",
            )
        })
    }

    fn write(&self, key: &str, auth: &AuthState) -> bool {
        serde_json::to_string(auth).is_ok_and(|serialized| self.secrets.set(key, &serialized))
    }
}

/// 用 `stored` 补上 `auth` 里没有登录的平台，返回补上的部分；两边都有时以 `auth` 里新登录的为准
fn fill_missing_logins(auth: &mut AuthState, stored: AuthState) -> AuthState {
    fn fill<T: Clone>(current: &mut Option<T>, stored: Option<T>) -> Option<T> {
        if current.is_some() {
            return None;
        }
        current.clone_from(&stored);
        stored
    }
    AuthState {
        netease: fill(&mut auth.netease, stored.netease),
        bilibili: fill(&mut auth.bilibili, stored.bilibili),
        youtube: fill(&mut auth.youtube, stored.youtube),
    }
}

fn load_legacy_auth(app: &AppHandle) -> AuthState {
    let Ok(store) = app.store(STORE_FILE) else {
        return AuthState::default();
    };
    store
        .get(STORE_KEY)
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default()
}

fn clear_legacy_auth(app: &AppHandle) {
    if let Ok(store) = app.store(STORE_FILE) {
        let _ = store.delete(STORE_KEY);
        let _ = store.save();
    }
}

fn has_any_auth(auth: &AuthState) -> bool {
    auth.netease.is_some() || auth.bilibili.is_some() || auth.youtube.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use neri_platform::auth::state::{BiliAuth, CookieEntry, NeteaseAuth};
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Default)]
    struct MemorySecrets {
        values: Mutex<HashMap<String, String>>,
        unreadable: AtomicBool,
        read_only: AtomicBool,
    }

    impl SecretStore for MemorySecrets {
        fn get(&self, key: &str) -> io::Result<Option<String>> {
            if key == AUTH_STATE_KEY && self.unreadable.load(Ordering::Relaxed) {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "no machine id"));
            }
            Ok(self.values.lock().unwrap().get(key).cloned())
        }

        fn set(&self, key: &str, value: &str) -> bool {
            if self.read_only.load(Ordering::Relaxed) {
                return false;
            }
            self.values.lock().unwrap().insert(key.into(), value.into());
            true
        }

        fn delete(&self, key: &str) -> bool {
            self.values.lock().unwrap().remove(key);
            true
        }
    }

    impl AuthStore<MemorySecrets> {
        fn with(auth: &AuthState) -> Self {
            let store = Self {
                secrets: MemorySecrets::default(),
                unmerged: AtomicBool::new(false),
            };
            assert!(store.save(auth));
            store
        }

        fn raw(&self, key: &str) -> Option<String> {
            self.secrets.values.lock().unwrap().get(key).cloned()
        }

        fn set_unreadable(&self, unreadable: bool) {
            self.secrets.unreadable.store(unreadable, Ordering::Relaxed);
        }
    }

    fn cookies(name: &str, value: &str) -> Vec<CookieEntry> {
        vec![CookieEntry {
            name: name.into(),
            value: value.into(),
            domain: ".example.com".into(),
        }]
    }

    fn netease(value: &str) -> Option<NeteaseAuth> {
        Some(NeteaseAuth {
            cookies: cookies("MUSIC_U", value),
            user_id: None,
            nickname: None,
            avatar_url: None,
        })
    }

    fn bilibili(value: &str) -> Option<BiliAuth> {
        Some(BiliAuth {
            cookies: cookies("SESSDATA", value),
            mid: None,
            nickname: None,
            avatar_url: None,
        })
    }

    fn values(auth: &AuthState) -> (Option<&str>, Option<&str>) {
        (
            auth.netease.as_ref().map(|a| a.cookies[0].value.as_str()),
            auth.bilibili.as_ref().map(|a| a.cookies[0].value.as_str()),
        )
    }

    fn stored_logins() -> AuthState {
        AuthState {
            netease: netease("old-netease"),
            bilibili: bilibili("old-bilibili"),
            youtube: None,
        }
    }

    #[test]
    fn unreadable_logins_are_never_overwritten_or_deleted() {
        let store = AuthStore::with(&stored_logins());
        let original = store.raw(AUTH_STATE_KEY);
        store.set_unreadable(true);

        let mut auth = store.load().expect("unreadable is not the same as absent");
        assert_eq!(values(&auth), (None, None));
        auth.netease = netease("new-netease");
        assert!(store.save(&auth));
        assert_eq!(store.raw(AUTH_STATE_KEY), original);
        // 这期间再登出也只影响另存的那份
        assert!(store.save(&AuthState::default()));
        assert_eq!(store.raw(AUTH_STATE_KEY), original);
        assert_eq!(store.raw(AUTH_PENDING_KEY), None);
    }

    #[test]
    fn logins_made_meanwhile_are_merged_once_the_file_is_readable_again() {
        let store = AuthStore::with(&stored_logins());
        store.set_unreadable(true);
        let mut auth = store.load().unwrap();
        auth.netease = netease("new-netease");
        assert!(store.save(&auth));
        // 一直读不出来时，重启也不丢这期间的登录
        assert_eq!(values(&store.load().unwrap()), (Some("new-netease"), None));

        store.set_unreadable(false);
        let restored = store.recover(&mut auth);
        assert_eq!(values(&restored), (None, Some("old-bilibili")));
        assert_eq!(values(&auth), (Some("new-netease"), Some("old-bilibili")));
        assert_eq!(store.raw(AUTH_PENDING_KEY), None);
        assert_eq!(
            values(&store.load().unwrap()),
            (Some("new-netease"), Some("old-bilibili"))
        );
        assert!(!has_any_auth(&store.recover(&mut auth)));
    }

    #[test]
    fn pending_logins_are_merged_on_the_next_start() {
        let store = AuthStore::with(&stored_logins());
        store.set_unreadable(true);
        let mut auth = store.load().unwrap();
        auth.netease = netease("new-netease");
        assert!(store.save(&auth));
        store.set_unreadable(false);

        // 合并结果写不回去时保留另存的那份
        store.secrets.read_only.store(true, Ordering::Relaxed);
        let merged = (Some("new-netease"), Some("old-bilibili"));
        assert_eq!(values(&store.load().unwrap()), merged);
        assert!(store.raw(AUTH_PENDING_KEY).is_some());

        store.secrets.read_only.store(false, Ordering::Relaxed);
        assert_eq!(values(&store.load().unwrap()), merged);
        assert_eq!(store.raw(AUTH_PENDING_KEY), None);
        assert_eq!(values(&store.load().unwrap()), merged);
    }

    #[test]
    fn an_unknown_login_format_is_kept() {
        let store = AuthStore::with(&stored_logins());
        store.secrets.set(AUTH_STATE_KEY, "[\"newer format\"]");
        assert!(!has_any_auth(&store.load().unwrap()));
        assert!(store.save(&stored_logins()));
        assert_eq!(
            store.raw(AUTH_STATE_KEY).as_deref(),
            Some("[\"newer format\"]")
        );
    }

    #[test]
    fn logging_out_deletes_a_readable_store() {
        let store = AuthStore::with(&stored_logins());
        assert_eq!(
            values(&store.load().unwrap()),
            (Some("old-netease"), Some("old-bilibili"))
        );
        assert!(store.save(&AuthState::default()));
        assert_eq!(store.raw(AUTH_STATE_KEY), None);
        assert!(store.load().is_none());
    }
}
