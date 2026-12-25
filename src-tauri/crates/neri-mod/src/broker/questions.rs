//! 模组用到一项关着的权限或选项时，决定要不要问用户。
//!
//! 只有人在等结果的时候才问，问过几次和“不再提示”随安装信息一起保存。
//! 问题由应用自己的界面显示，回答也只能从那里来，脚本没有办法替用户回答

use std::collections::HashSet;
use std::sync::atomic::Ordering;

use parking_lot::Mutex;
use serde_json::json;

use crate::manifest::Permission;
use crate::runtime::json::{is_null, json};
use crate::runtime::{Caller, Json};
use crate::store::InstalledMod;

/// 前两次只有同意和拒绝
const MUTE_FROM: u32 = 3;
const MAX_REASON_CHARS: usize = 120;

/// 模组想打开的一项
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wish {
    Permission(Permission),
    /// 模组自己的一个开关，名称和说明都是模组写的
    Option(String),
}

impl Wish {
    /// 用来记问过几次。权限的名字里没有冒号，两类不会撞在一起
    pub fn key(&self) -> String {
        match self {
            Self::Permission(permission) => permission.id().to_owned(),
            Self::Option(setting) => format!("setting:{setting}"),
        }
    }

    /// 清单里没有这一项时为空，更新以后去掉的也算
    pub fn find(installed: &InstalledMod, key: &str) -> Option<Self> {
        match key.strip_prefix("setting:") {
            Some(setting) => installed
                .has_switch(setting)
                .then(|| Self::Option(setting.to_owned())),
            None => Permission::find(key)
                .filter(|permission| installed.manifest.requests(*permission))
                .map(Self::Permission),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Consent {
    Allow,
    Deny,
    /// 拒绝，并且不再提示
    Never,
}

impl Consent {
    /// 应用没有开在用户眼前时没有回答，不算问过
    pub(crate) fn read(answer: &Json) -> Option<Self> {
        if is_null(answer) {
            return None;
        }
        Some(match answer.get() {
            "\"allow\"" => Self::Allow,
            "\"never\"" => Self::Never,
            _ => Self::Deny,
        })
    }
}

#[derive(Default)]
pub(crate) struct Questions {
    turn: tokio::sync::Mutex<()>,
    /// 这次打开应用以后问过的
    asked: Mutex<HashSet<String>>,
}

impl Questions {
    /// 用户刚点过的随时可以问；不是的话，同一项从打开应用到关掉只问一次
    pub(crate) fn may_ask(&self, installed: &InstalledMod, wish: &Wish, caller: &Caller) -> bool {
        // 清单里没有写的不问，用户装它的时候没见过这一项
        let unknown = Wish::find(installed, &wish.key()).is_none();
        let finished = caller.has_left() || caller.has_refused();
        if unknown || finished || !installed.running() || installed.muted.contains(&wish.key()) {
            return false;
        }
        self.asked.lock().insert(name(installed.id(), wish)) || caller.tapped
    }

    /// 一次只问一件
    pub(crate) async fn turn(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.turn.lock().await
    }

    /// 用户愿意重新被问，或者这次其实没有显示出来
    pub(crate) fn forget(&self, mod_id: &str, wish: &Wish) {
        self.asked.lock().remove(&name(mod_id, wish));
    }

    /// 交给界面显示的内容。`reason` 是模组写的，界面必须把它和应用自己的说明分开
    pub(crate) fn describe(installed: &InstalledMod, wish: &Wish, reason: &str) -> Json {
        let times = installed.asked.get(&wish.key()).copied().unwrap_or(0) + 1;
        let (permission, setting) = match wish {
            Wish::Permission(permission) => (Some(permission.id()), None),
            Wish::Option(setting) => (None, Some(setting)),
        };
        json(&json!({
            "permission": permission,
            "setting": setting,
            "reason": tidy(reason),
            "canMute": times >= MUTE_FROM,
        }))
    }

    /// 记下这一次拒绝
    pub(crate) fn refuse(
        installed: &mut InstalledMod,
        wish: &Wish,
        consent: Consent,
        caller: &Caller,
    ) {
        caller.refused.store(true, Ordering::Relaxed);
        let key = wish.key();
        let times = installed.asked.entry(key.clone()).or_default();
        *times += 1;
        if consent == Consent::Never && *times >= MUTE_FROM {
            installed.muted.insert(key);
        }
    }
}

fn name(mod_id: &str, wish: &Wish) -> String {
    format!("{mod_id}/{}", wish.key())
}

/// 换行、控制字符和改变文字方向的符号都能让一句话看起来像应用自己的说明
fn tidy(reason: &str) -> String {
    let plain: String = reason
        .chars()
        .map(|char| if char.is_whitespace() { ' ' } else { char })
        .filter(|char| !char.is_control() && !is_format(*char))
        .collect();
    plain.trim().chars().take(MAX_REASON_CHARS).collect()
}

/// Unicode 里只影响排版、自己看不见的那些字符
fn is_format(char: char) -> bool {
    matches!(char,
        '\u{AD}' | '\u{600}'..='\u{605}' | '\u{61C}' | '\u{6DD}' | '\u{70F}' | '\u{180E}'
        | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}'
        | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}' | '\u{E0001}' | '\u{E0020}'..='\u{E007F}')
}
