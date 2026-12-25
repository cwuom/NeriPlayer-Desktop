use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::manifest::{ModContributions, ModKind, ModManifest, ModSettingType, Permission};

const MAX_HALT_CHARS: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ModHalt {
    /// 反复超时或占满内存，由应用停用，用户重新打开开关即可再试
    Faulty,
}

/// 洛雪源什么时候参与播放
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LxMode {
    /// 平台放不了才用
    #[default]
    Fallback,
    /// 每首歌都先问洛雪源，失败再用平台自己的地址
    Always,
}

/// 账号卡片上除了名字以外的内容，都由模组给出。`expires_at` 是 `badge` 到什么时候为止
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ModAccountCard {
    pub avatar_url: Option<String>,
    pub detail: Option<String>,
    pub badge: Option<String>,
    pub expires_at: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ModUpdateNotice {
    pub log: String,
    pub url: Option<String>,
}

/// 洛雪脚本归自带的“洛雪音源”管，那边关掉或收回权限，导入的脚本同样失效
#[derive(Debug, Clone, PartialEq)]
pub struct ModGroup {
    pub running: bool,
    pub grants: BTreeSet<String>,
}

/// 一个已安装模组的完整状态。
/// `grants` 只记录用户同意过的权限，清单新增的不会自动出现在这里，更新模组不等于扩大授权
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct InstalledMod {
    pub manifest: ModManifest,
    pub sha256: String,
    pub enabled: bool,
    pub grants: BTreeSet<String>,
    /// 用户在登录表单里亲手填写的服务器
    pub server_hosts: Vec<String>,
    pub contributions: ModContributions,
    /// `contributions` 是哪个版本说的。和 `sha256` 不一样时，现在这一版还没有启动好过
    pub declared_by: String,
    pub halt: Option<ModHalt>,
    pub halt_message: String,
    /// 应用替用户停用的，还没有告诉过用户
    pub halt_news: bool,
    pub installed_at: i64,
    pub update_notice: Option<ModUpdateNotice>,
    pub account_name: Option<String>,
    /// 登录或上一次续期的时刻，也用来认出换过账号
    pub account_at: i64,
    /// 用户自己登录的时刻，续期不算。同名的账号可能在两台服务器上，看名字分不出来
    pub signed_in_at: i64,
    /// 续不上了，要用户重新登录一次
    pub account_expired: bool,
    pub account_card: ModAccountCard,
    /// 用户打开了的同步
    pub synced: BTreeSet<String>,
    pub lx_mode: LxMode,
    /// 用户为它的音源单独选的音质，存的是档位的编号，空着时跟着应用的设置走
    pub quality: Option<String>,
    pub download_quality: Option<String>,
    /// 随应用附带，不能卸载
    pub bundled: bool,
    /// 默认打开的自带模组已经替用户打开过一次，之后开还是关都听用户的
    pub defaulted: bool,
    /// 多个模组改同一处外观时，最后打开的生效
    pub activated_at: i64,
    /// 每一项权限或选项被拒绝过几次，第三次起才给“不再提示”
    pub asked: BTreeMap<String, u32>,
    /// 用户选了“不再提示”的，自己打开它或在详情页恢复以前都不再问
    pub muted: BTreeSet<String>,
    /// 由几个文件组成时，包里的全部路径。单个脚本时为空
    pub files: Vec<String>,
    /// 解开以后一共多大
    pub size_bytes: u64,
    /// 想要首页的模组按它从小到大排队，0 是还没排上，-1 是用户把首页要回去了
    pub home_turn: i64,
    #[serde(skip)]
    pub group: Option<ModGroup>,
    /// 设置改过几次。改过以后，这个模组之前的回答就不一定对了
    #[serde(skip)]
    pub settings_revision: u32,
    /// 正在登录的那个服务器，登录完就没有了。不写盘，登录到一半应用被关掉也不会多留下一个能访问的服务器
    #[serde(skip)]
    pub signing_in_hosts: Vec<String>,
}

impl InstalledMod {
    pub fn id(&self) -> &str {
        &self.manifest.id
    }

    /// 用户自己拨的那个开关。它所属的总开关关着时，这里仍然是打开的
    pub fn switched_on(&self) -> bool {
        self.enabled && self.halt.is_none()
    }

    pub fn running(&self) -> bool {
        self.switched_on() && self.group.as_ref().is_none_or(|group| group.running)
    }

    pub fn is_granted(&self, permission: Permission) -> bool {
        let id = permission.id();
        self.grants.contains(id)
            && self.manifest.requests(permission)
            && self
                .group
                .as_ref()
                .is_none_or(|group| group.grants.contains(id))
    }

    /// 换上了新的版本，它还没说自己有什么
    pub(crate) fn awaits_start(&self) -> bool {
        self.running() && self.declared_by != self.sha256
    }

    pub(crate) fn is_script_host(&self) -> bool {
        self.manifest.kind == ModKind::Lx
    }

    /// 获准访问的主机，没有联网权限时一个也没有
    pub(crate) fn allowed_hosts(&self) -> Vec<&str> {
        if !self.is_granted(Permission::Network) {
            return Vec::new();
        }
        [
            &self.manifest.network_hosts,
            &self.server_hosts,
            &self.signing_in_hosts,
        ]
        .into_iter()
        .flatten()
        .map(String::as_str)
        .collect()
    }

    /// `news` 表示用户没在看着它，要另外说一声
    pub(crate) fn halted(mut self, halt: ModHalt, message: &str, news: bool) -> Self {
        self.halt = Some(halt);
        self.halt_message = message.chars().take(MAX_HALT_CHARS).collect();
        self.halt_news = news;
        self
    }

    pub(crate) fn clear_halt(&mut self) {
        self.halt = None;
        self.halt_message.clear();
        self.halt_news = false;
    }

    /// 当作从来没有问过这一项
    pub(crate) fn forget_question(&mut self, key: &str) {
        self.asked.remove(key);
        self.muted.remove(key);
    }

    pub(crate) fn has_switch(&self, key: &str) -> bool {
        self.manifest
            .settings
            .iter()
            .any(|setting| setting.key == key && setting.kind == ModSettingType::Switch)
    }
}
