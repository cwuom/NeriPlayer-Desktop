//! 服务器账号，整份加密存放（见 `neri_common::security`）

use std::io;
use std::sync::{Arc, LazyLock};

use neri_common::security;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use super::cover::CoverReference;
use super::error::{FailureKind, SubsonicResult};
use super::profile::ServerProfile;

const STORE_VERSION: u32 = 1;

#[derive(Clone, PartialEq, Eq)]
pub struct Credentials {
    pub profile: ServerProfile,
    pub password: String,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "Credentials(profile={})", self.profile.id)
    }
}

#[derive(Serialize, Deserialize)]
struct StoredAccounts {
    version: u32,
    accounts: Vec<StoredAccount>,
}

#[derive(Serialize, Deserialize)]
struct StoredAccount {
    #[serde(flatten)]
    profile: ServerProfile,
    password: String,
}

/// 凭据的读写入口；测试换成内存实现
pub trait SecretStorage: Send + Sync {
    fn read(&self) -> io::Result<Option<String>>;
    fn write(&self, value: &str) -> bool;
}

struct AppSecrets;

impl SecretStorage for AppSecrets {
    fn read(&self) -> io::Result<Option<String>> {
        security::get_secret(security::SUBSONIC_ACCOUNTS_KEY)
    }

    fn write(&self, value: &str) -> bool {
        security::set_secret(security::SUBSONIC_ACCOUNTS_KEY, value)
    }
}

pub struct AccountStore {
    storage: Box<dyn SecretStorage>,
    /// None 表示还没读过；读失败时保持 None，下次再试，绝不当成空列表写回去
    accounts: Mutex<Option<Vec<Credentials>>>,
}

static SHARED: LazyLock<Arc<AccountStore>> =
    LazyLock::new(|| Arc::new(AccountStore::new(Box::new(AppSecrets))));

impl AccountStore {
    pub fn new(storage: Box<dyn SecretStorage>) -> Self {
        Self {
            storage,
            accounts: Mutex::new(None),
        }
    }

    /// 播放、下载、封面分布在好几个 crate 里，都要能在发送时签名，所以进程内只有一份
    pub fn shared() -> &'static Arc<AccountStore> {
        &SHARED
    }

    fn with_accounts<T>(
        &self,
        run: impl FnOnce(&mut Vec<Credentials>) -> SubsonicResult<T>,
    ) -> SubsonicResult<T> {
        let mut accounts = self.accounts.lock();
        if accounts.is_none() {
            *accounts = Some(self.load()?);
        }
        run(accounts.as_mut().expect("accounts were just loaded"))
    }

    fn load(&self) -> SubsonicResult<Vec<Credentials>> {
        let raw = self.storage.read().map_err(|error| {
            log::warn!(target: "subsonic", "stored server accounts unreadable: {error}");
            FailureKind::Storage
        })?;
        let Some(raw) = raw.filter(|raw| !raw.trim().is_empty()) else {
            return Ok(Vec::new());
        };
        // 错误文字会带上出错的内容，只记类别
        let stored: StoredAccounts = serde_json::from_str(&raw).map_err(|error| {
            log::warn!(target: "subsonic", "stored server accounts malformed: {:?}", error.classify());
            FailureKind::Storage
        })?;
        if stored.version != STORE_VERSION {
            log::warn!(target: "subsonic", "stored server accounts use version {}", stored.version);
            return Err(FailureKind::Storage.into());
        }
        Ok(stored
            .accounts
            .into_iter()
            .filter(|account| account.profile.is_well_formed())
            .map(|account| Credentials {
                profile: account.profile,
                password: account.password,
            })
            .collect())
    }

    /// 先写成功再更新内存，写失败时界面看到的仍是磁盘上的内容
    fn replace(
        &self,
        accounts: &mut Vec<Credentials>,
        updated: Vec<Credentials>,
    ) -> SubsonicResult<()> {
        let stored = StoredAccounts {
            version: STORE_VERSION,
            accounts: updated
                .iter()
                .map(|account| StoredAccount {
                    profile: account.profile.clone(),
                    password: account.password.clone(),
                })
                .collect(),
        };
        let written =
            serde_json::to_string(&stored).is_ok_and(|serialized| self.storage.write(&serialized));
        if !written {
            log::warn!(target: "subsonic", "server accounts not saved");
            return Err(FailureKind::Storage.into());
        }
        *accounts = updated;
        Ok(())
    }

    pub fn profiles(&self) -> SubsonicResult<Vec<ServerProfile>> {
        self.with_accounts(|accounts| {
            Ok(accounts
                .iter()
                .map(|account| account.profile.clone())
                .collect())
        })
    }

    pub fn credentials(&self, profile_id: &str) -> SubsonicResult<Credentials> {
        self.with_accounts(|accounts| {
            accounts
                .iter()
                .find(|account| account.profile.enabled && account.profile.id == profile_id)
                .cloned()
                .ok_or_else(|| FailureKind::AccountUnavailable.into())
        })
    }

    /// 修改账号用：窗口打开后账号又被改过时直接拒绝，不拿它去登录
    pub fn credentials_at(
        &self,
        profile_id: &str,
        expected_revision: u64,
    ) -> SubsonicResult<Credentials> {
        let credentials = self.credentials(profile_id)?;
        if credentials.profile.revision != expected_revision {
            return Err(FailureKind::ConfigChanged.into());
        }
        Ok(credentials)
    }

    /// 封面地址里只有账号指纹；同一账号重复添加时用最后一份
    pub fn cover_credentials(&self, cover: &CoverReference) -> SubsonicResult<Credentials> {
        self.with_accounts(|accounts| {
            accounts
                .iter()
                .rev()
                .find(|account| account.profile.enabled && cover.belongs_to(&account.profile))
                .cloned()
                .ok_or_else(|| FailureKind::AccountUnavailable.into())
        })
    }

    pub fn is_current(&self, profile: &ServerProfile) -> bool {
        self.credentials(&profile.id)
            .is_ok_and(|current| current.profile.revision == profile.revision)
    }

    pub fn add(&self, credentials: Credentials) -> SubsonicResult<()> {
        self.with_accounts(|accounts| {
            if accounts
                .iter()
                .any(|account| account.profile.id == credentials.profile.id)
            {
                return Err(FailureKind::ConfigChanged.into());
            }
            let mut updated = accounts.clone();
            log::info!(target: "subsonic", "server account added: profile={}", credentials.profile.id);
            updated.push(credentials);
            self.replace(accounts, updated)
        })
    }

    /// `expected_revision` 对不上说明登录验证期间配置被改过，这次的结果作废
    pub fn update(&self, credentials: Credentials, expected_revision: u64) -> SubsonicResult<()> {
        self.with_accounts(|accounts| {
            let mut updated = accounts.clone();
            let slot = updated
                .iter_mut()
                .find(|account| {
                    account.profile.id == credentials.profile.id
                        && account.profile.revision == expected_revision
                        && account.profile.base_url == credentials.profile.base_url
                        && account.profile.username == credentials.profile.username
                })
                .ok_or(FailureKind::ConfigChanged)?;
            log::info!(
                target: "subsonic",
                "server account updated: profile={}, revision={}",
                credentials.profile.id,
                credentials.profile.revision,
            );
            *slot = credentials;
            self.replace(accounts, updated)
        })
    }

    pub fn remove(&self, profile_id: &str) -> SubsonicResult<()> {
        self.with_accounts(|accounts| {
            let updated: Vec<_> = accounts
                .iter()
                .filter(|account| account.profile.id != profile_id)
                .cloned()
                .collect();
            if updated.len() == accounts.len() {
                return Ok(());
            }
            log::info!(target: "subsonic", "server account removed: profile={profile_id}");
            self.replace(accounts, updated)
        })
    }
}
