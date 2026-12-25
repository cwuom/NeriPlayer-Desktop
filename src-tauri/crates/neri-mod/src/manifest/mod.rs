//! 模组的清单：名字、权限、设置项，以及它运行以后声明的接入点

mod contributions;
mod languages;
mod network_rule;
mod parser;
mod permissions;

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use contributions::*;
pub(crate) use languages::mod_languages;
pub(crate) use network_rule::{NetworkRule, ANY as ANY_HOST};
pub use parser::{is_valid_id, parse_manifest, API_LEVEL, MAX_SCRIPT_CHARS};
pub use permissions::{hook_permission, Permission, Risk};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ManifestProblem {
    MissingHeader,
    MissingName,
    InvalidId,
    UnsupportedApi,
    UnknownPermission,
    InvalidHost,
    InvalidSetting,
    InvalidUpdateUrl,
    TooLarge,
    /// 包里的文件太多，或者解开以后太大
    PackageTooLarge,
    /// 不是 ZIP，或者解不开
    InvalidArchive,
    /// 包里没有 mod.js
    MissingEntry,
    /// 文件名或路径不能用，说明里是哪一个和为什么
    InvalidPath,
    /// i18n 里的文件写错了
    InvalidWords,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ManifestError {
    pub problem: ManifestProblem,
    pub detail: String,
}

impl ManifestError {
    pub(crate) fn new(problem: ManifestProblem, detail: impl Into<String>) -> Self {
        Self {
            problem,
            detail: detail.into(),
        }
    }
}

impl fmt::Display for ManifestError {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(output, "{:?}: {}", self.problem, self.detail)
    }
}

impl std::error::Error for ManifestError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ModKind {
    #[default]
    Neri,
    /// 洛雪自定义源
    Lx,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ModManifest {
    pub id: String,
    pub kind: ModKind,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    pub homepage: String,
    pub update_url: String,
    pub api: u32,
    pub permissions: Vec<String>,
    pub network_hosts: Vec<String>,
    pub settings: Vec<ModSetting>,
    /// 24×24 画布上的 SVG 路径，重叠的部分镂空；线条图标在前面写 `stroke=线宽`
    pub icon: String,
    /// `#RRGGBB`，只取色相，深浅由应用按主题决定
    pub color: String,
}

impl ModManifest {
    pub fn requests(&self, permission: Permission) -> bool {
        self.permissions.iter().any(|id| id == permission.id())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ModSettingType {
    Switch,
    Select,
    Slider,
    Text,
    /// 没有值，点了以后交给 `neri.settings.onClick` 登记的函数
    Button,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModSettingOption {
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

fn one() -> f64 {
    1.0
}

/// 模组声明的一个设置项，由应用用统一控件渲染，模组只能读到结果
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModSetting {
    pub key: String,
    #[serde(rename = "type")]
    pub kind: ModSettingType,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default)]
    pub options: Vec<ModSettingOption>,
    #[serde(default)]
    pub min: f64,
    #[serde(default = "one")]
    pub max: f64,
    #[serde(default)]
    pub step: f64,
}

/// 24×24 画布上的矢量图标。`selected` 是选中时换用的图层，省略时两种状态一样
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ModIcon {
    pub layers: Vec<ModIconLayer>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected: Option<Vec<ModIconLayer>>,
}

/// 先缩放、旋转，再移到 `x`、`y`。`color` 省略时跟随所在位置的主题色；`stroke` 是线宽，省略时填充
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ModIconLayer {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stroke: Option<f64>,
    pub alpha: f64,
    pub x: f64,
    pub y: f64,
    pub scale: f64,
    pub rotate: f64,
    pub even_odd: bool,
}

impl Default for ModIconLayer {
    fn default() -> Self {
        Self {
            path: String::new(),
            color: None,
            stroke: None,
            alpha: 1.0,
            x: 0.0,
            y: 0.0,
            scale: 1.0,
            rotate: 0.0,
            even_odd: false,
        }
    }
}
