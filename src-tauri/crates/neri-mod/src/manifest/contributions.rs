//! 模组运行一次后声明的全部接入点，随模组一起存盘。应用启动时只读这份快照：
//! 背景、文字、菜单直接生效，音源直接出现在列表里，都不需要启动脚本引擎

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::ModIcon;

macro_rules! declared {
    ($(#[$note:meta])* pub struct $name:ident { $($(#[$field_note:meta])* pub $field:ident : $kind:ty $(= $default:expr)?),* $(,)? }) => {
        $(#[$note])*
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase", default)]
        pub struct $name { $($(#[$field_note])* pub $field: $kind),* }

        impl Default for $name {
            fn default() -> Self {
                Self { $($field: declared!(@value $($default)?)),* }
            }
        }
    };
    (@value $default:expr) => { $default };
    (@value) => { Default::default() };
}

declared! {
    pub struct ModContributions {
        pub events: Vec<String>,
        pub hooks: Vec<String>,
        pub source: Option<ModSourceSpec>,
        pub lx_sources: BTreeMap<String, LxSourceSpec>,
        pub menu: Vec<ModMenuItem>,
        pub tasks: Vec<ModTask>,
        pub server: Option<ModServerSpec>,
        pub audio: Vec<ModSoundNode>,
        pub live: Option<ModLiveSpec>,
        pub ui: ModUi,
        pub gestures: Vec<ModGesture>,
        pub pages: Vec<ModPageSpec>,
        pub buttons: Vec<ModBarButton>,
        pub tabs: Vec<ModPageTab>,
        pub cards: Vec<ModCard>,
        pub home: Option<ModHomeSpec>,
    }
}

declared! {
    /// 模组自己的一个页面。内容要打开以后才由脚本给出
    pub struct ModPageSpec {
        pub id: String,
        pub title: String,
        pub icon: Option<ModIcon>,
        pub description: String,
        pub inset: Option<f64>,
        /// 只给卡片、标签或别的页面用，不列在模组详情里。照样能打开
        pub hidden: bool,
    }
}

declared! {
    /// 要打开的页面和交给它的参数。歌单、专辑和歌手不为空时打开的是自己音源里的那一个
    pub struct ModPageTarget {
        pub page: String,
        pub params: Map<String, Value>,
        pub playlist: Option<Map<String, Value>>,
        pub album: Option<Map<String, Value>>,
        pub artist: Option<Map<String, Value>>,
        pub section: Option<Map<String, Value>>,
    }
}

declared! {
    /// 顶栏上的按钮。`page` 为空时由脚本处理点击；`badge` 是空文字时只显示一个小圆点
    pub struct ModBarButton {
        pub id: String,
        pub place: String,
        pub title: String,
        pub icon: Option<ModIcon>,
        pub badge: Option<String>,
        pub page: Option<ModPageTarget>,
    }
}

declared! {
    /// 直接显示一个页面的标签，标题省略时用页面的标题
    pub struct ModPageTab {
        pub id: String,
        pub place: String,
        pub page: ModPageTarget,
        pub title: Option<String>,
        pub icon: Option<ModIcon>,
        pub source: bool,
    }
}

declared! {
    /// 放在应用自己的页面里的一块，内容是 `page` 那一页的前面几块
    pub struct ModCard {
        pub id: String,
        pub place: String,
        pub page: ModPageTarget,
        pub title: Option<String>,
    }
}

declared! {
    /// 模组想要的首页。`page` 不为空时整页换成它，否则只是排应用自己的那些部分
    pub struct ModHomeSpec {
        pub page: Option<ModPageTarget>,
        pub order: Vec<String>,
        pub hidden: Vec<String>,
    }
}

declared! {
    /// 应用开着的时候每隔 `hours` 小时做一次的事
    pub struct ModTask {
        pub id: String,
        pub hours: f64,
    }
}

declared! {
    /// 模组开放的端口，每个模组最多一个
    pub struct ModServerSpec {
        pub port: u16,
        pub lan: bool,
        pub open: bool,
        pub origins: Vec<String>,
        pub routes: Vec<String>,
    }
}

declared! {
    /// 效果链里的一环。没写的参数用默认值
    pub struct ModSoundNode {
        pub id: String,
        #[serde(rename = "type")]
        pub kind: String,
        pub values: BTreeMap<String, f64>,
    }
}

declared! {
    pub struct ModLiveSpec {
        pub bands: i64 = 32,
        pub fps: i64 = 20,
        pub waveform: i64,
        pub background: bool,
        pub listener: i64,
    }
}

declared! {
    pub struct ModSourceSpec {
        pub name: String,
        pub qualities: Vec<String>,
        pub methods: Vec<String>,
        pub login: Option<ModLoginSpec>,
        pub icon: Option<ModIcon>,
        /// 由模组自己命名的档位，四个通用的不在里面
        pub levels: Vec<ModQualityLevel>,
        /// 能搜哪几类，空的就是只能搜歌
        pub kinds: Vec<ModListKind>,
        pub tags: Vec<ModSourceTag>,
        /// 哪些网站的链接归这个模组认
        pub link_hosts: Vec<String>,
    }
}

declared! {
    pub struct ModQualityLevel {
        pub id: String,
        pub title: String,
        pub detail: Option<String>,
        pub like: Option<String>,
    }
}

declared! {
    pub struct ModListKind {
        pub id: String,
        pub title: Option<String>,
        #[serde(rename = "type")]
        pub kind: Option<String>,
    }
}

declared! {
    pub struct ModSourceTag {
        pub id: String,
        pub title: String,
    }
}

declared! {
    /// 填表、扫码和网页三种登录方式可以只提供一种，也可以都有，由用户挑
    pub struct ModLoginSpec {
        pub hint: String,
        pub fields: Vec<ModLoginField>,
        pub form: bool = true,
        pub qr: bool,
        pub web: Option<ModWebLogin>,
    }
}

declared! {
    /// 在网页上登录。出现 `done` 里的全部 Cookie 就算登录好了
    pub struct ModWebLogin {
        pub url: String,
        pub done: Vec<String>,
    }
}

declared! {
    /// `type` 是 `server` 的那一格，用户填写后该主机才会加入这个模组的联网名单
    pub struct ModLoginField {
        pub key: String,
        pub title: String,
        #[serde(rename = "type")]
        pub kind: String = "text".into(),
        pub placeholder: String,
    }
}

declared! {
    pub struct LxSourceSpec {
        pub name: String,
        pub qualities: Vec<String>,
    }
}

declared! {
    /// `sources` 为空时每首歌的菜单里都有，否则只出现在来自这些平台或模组的歌上
    pub struct ModMenuItem {
        pub id: String,
        pub title: String,
        pub icon: Option<ModIcon>,
        pub sources: Vec<String>,
        pub targets: Vec<String> = vec!["song".into()],
    }
}

declared! {
    pub struct ModUi {
        #[serde(flatten)]
        pub look: ModLook,
        pub schedule: Vec<ModScheduledLook>,
    }
}

declared! {
    /// 外观的一层
    pub struct ModLook {
        pub background: Option<ModBackground>,
        pub effects: BTreeMap<String, ModEffect>,
        pub texts: BTreeMap<String, BTreeMap<String, String>>,
        pub icons: BTreeMap<String, ModIcon>,
        pub theme: Option<ModTheme>,
        pub cover_motion: Option<ModCoverMotion>,
    }
}

declared! {
    /// 只在指定日期生效的外观，盖在同一个模组平时的外观上面
    pub struct ModScheduledLook {
        pub dates: Vec<ModDateRange>,
        #[serde(flatten)]
        pub look: ModLook,
    }
}

declared! {
    /// 起止两天都包含在内。`MM-dd` 每年重复，可以跨年；`yyyy-MM-dd` 只算那一年
    pub struct ModDateRange {
        pub from: String,
        pub to: Option<String>,
    }
}

declared! {
    pub struct ModTheme {
        pub color: String,
        pub follow_cover: bool,
    }
}

declared! {
    /// 换歌时播放页的封面怎样过渡
    pub struct ModCoverMotion {
        pub style: Option<String>,
        pub always: bool,
        pub stiffness: Option<f64>,
        pub damping: Option<f64>,
        pub top: Option<String>,
        pub poses: Vec<ModCoverPose>,
    }
}

declared! {
    pub struct ModCoverPose {
        pub at: f64,
        pub x: f64,
        pub y: f64,
        pub scale: f64 = 1.0,
        pub rotate: f64,
        pub rotate_x: f64,
        pub rotate_y: f64,
        pub alpha: f64 = 1.0,
        pub pivot_x: f64 = 0.5,
        pub pivot_y: f64 = 0.5,
    }
}

declared! {
    /// 省略的字段保持应用默认值。`shader` 为空时只调整内置背景的参数
    pub struct ModBackground {
        pub shader: Option<String>,
        pub uniforms: Option<Map<String, Value>>,
        pub speed: Option<f64>,
        pub reactivity: Option<f64>,
        pub saturation: Option<f64>,
        pub brightness: Option<f64>,
        pub colors: Option<Vec<String>>,
    }
}

declared! {
    pub struct ModEffect {
        pub shader: String,
        pub slot: String = "player.overlay".into(),
        pub uniforms: Option<Map<String, Value>>,
        pub alpha: f64 = 1.0,
    }
}

declared! {
    pub struct ModGesture {
        pub area: String,
        pub kind: String,
        pub replace: bool,
    }
}

/// 里面的内容由模组自己解释，写成 null 的也要原样留着
const OPAQUE: [&str; 6] = [
    "params", "playlist", "album", "artist", "section", "uniforms",
];

/// 脚本写成 null 的项当作没有写，和 Android 一样用默认值
fn without_nulls(value: Value) -> Value {
    match value {
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .filter(|(_, value)| !value.is_null())
                .map(|(name, value)| {
                    let kept = if OPAQUE.contains(&name.as_str()) {
                        value
                    } else {
                        without_nulls(value)
                    };
                    (name, kept)
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(without_nulls).collect()),
        other => other,
    }
}

impl ModContributions {
    pub(crate) fn read(declared: Value) -> serde_json::Result<Self> {
        serde_json::from_value(without_nulls(declared))
    }
}

const MAX_TASKS: usize = 10;
pub(crate) const TASK_HOURS: std::ops::RangeInclusive<f64> = 0.5..=720.0;

impl ModPageTarget {
    /// 打开的是应用自己的歌单、专辑或歌手页
    pub(crate) fn is_native(&self) -> bool {
        self.playlist.is_some() || self.album.is_some() || self.artist.is_some()
    }
}

impl ModContributions {
    pub(crate) fn kept_tasks(&self) -> impl Iterator<Item = &ModTask> {
        self.tasks.iter().take(MAX_TASKS)
    }

    /// 写得和实际做的不一样的地方，写进模组的日志，不然作者只能猜
    pub(crate) fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        let (first, last) = (TASK_HOURS.start(), TASK_HOURS.end());
        for (index, task) in self.tasks.iter().enumerate() {
            let id = &task.id;
            if index >= MAX_TASKS {
                problems.push(format!(
                    "task {id} is ignored, a mod can have up to {MAX_TASKS} tasks"
                ));
            } else if !TASK_HOURS.contains(&task.hours) {
                problems.push(format!(
                    "task {id}: hours must be from {first} to {last}, {} was changed to the nearest",
                    task.hours
                ));
            }
        }
        let mut entry = |what: String, target: Option<&ModPageTarget>| {
            let Some(target) = target.filter(|target| !target.is_native()) else {
                return;
            };
            if self.pages.iter().all(|page| page.id != target.page) {
                let page = &target.page;
                problems.push(format!("{what} is not shown, there is no page \"{page}\""));
            }
        };
        for button in &self.buttons {
            entry(format!("button {}", button.id), button.page.as_ref());
        }
        for tab in &self.tabs {
            entry(format!("tab {}", tab.id), Some(&tab.page));
        }
        for card in &self.cards {
            entry(format!("card {}", card.id), Some(&card.page));
        }
        let home = self.home.as_ref().and_then(|home| home.page.as_ref());
        entry("the page for Home".to_owned(), home);
        if self.source.is_none() {
            for tab in self.tabs.iter().filter(|tab| tab.source) {
                let id = &tab.id;
                problems.push(format!(
                    "tab {id} is meant for the source, but this mod has no source"
                ));
            }
        }
        problems
    }
}
