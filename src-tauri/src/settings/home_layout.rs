//! 首页栏目的顺序与隐藏（对齐 Android HomeSectionOrder）
//!
//! 有哪些栏目、默认顺序都由前端 `src/modules/home/homeLayout.ts` 决定，这里只负责存取，
//! 并把 Android 备份里的同类设置翻译过来。

use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, HashMap};

/// 前端默认隐藏的栏目，与 homeLayout.ts 的 DEFAULT_HIDDEN 保持一致
const DEFAULT_HIDDEN: &str = "my_playlists";

/// Android 的顺序键 → 桌面端的分组
const ANDROID_ORDER_KEYS: [(&str, &str); 5] = [
    ("home_major_order", "domestic"),
    ("home_trending_order", "trending"),
    ("home_radar_order", "radar"),
    ("home_recommended_order", "recommended"),
    ("international_home_order", "international"),
];

/// Android 用一个个开关存大栏目的显示状态
const ANDROID_MAJOR_SWITCHES: [(&str, &str); 4] = [
    ("home_card_trending", "trending"),
    ("home_card_radar", "radar"),
    ("home_card_recommended", "recommended"),
    ("home_card_bilibili", "bilibili"),
];

const ANDROID_HIDDEN_KEYS: [&str; 5] = [
    "home_trending_hidden",
    "home_radar_hidden",
    "home_recommended_hidden",
    "international_home_hidden",
    "international_home_feed_hidden",
];

/// 桌面端独有的栏目，Android 备份里没有，导入时保留本机的显示状态
const DESKTOP_SECTIONS: [&str; 7] = [
    "library",
    "recent",
    "local_music",
    "bili_favorites",
    "my_playlists",
    "bili_music_rank",
    "bili_music_hot",
];

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct HomeLayout {
    /// 分组 → 栏目顺序，只有改过的分组才有
    #[serde(default)]
    pub order: BTreeMap<String, Vec<String>>,
    #[serde(default = "default_hidden")]
    pub hidden: Vec<String>,
}

fn default_hidden() -> Vec<String> {
    vec![DEFAULT_HIDDEN.into()]
}

impl Default for HomeLayout {
    fn default() -> Self {
        Self {
            order: BTreeMap::new(),
            hidden: default_hidden(),
        }
    }
}

/// 类型不对时当作没设置，不能因为这一项让整份设置回退默认值
pub(super) fn lenient_home_layout<'de, D>(deserializer: D) -> Result<HomeLayout, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

fn split_ids(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect()
}

impl HomeLayout {
    /// 叠加 Android 备份里的首页设置。Android 恢复默认时存空串或不存键，所以只要备份里有任意一个
    /// 首页键，缺的就按默认处理；一个都没有（旧版备份）时保留本机的
    pub fn apply_android(
        &mut self,
        booleans: &HashMap<String, bool>,
        strings: &HashMap<String, String>,
    ) {
        let known = ANDROID_ORDER_KEYS
            .iter()
            .any(|(key, _)| strings.contains_key(*key))
            || ANDROID_HIDDEN_KEYS
                .iter()
                .any(|key| strings.contains_key(*key))
            || ANDROID_MAJOR_SWITCHES
                .iter()
                .any(|(key, _)| booleans.contains_key(*key));
        if !known {
            return;
        }
        for (key, group) in ANDROID_ORDER_KEYS {
            let order = strings.get(key).map(|value| split_ids(value));
            match order.filter(|ids| !ids.is_empty()) {
                Some(ids) => self.order.insert(group.into(), ids),
                None => self.order.remove(group),
            };
        }
        self.hidden
            .retain(|id| DESKTOP_SECTIONS.contains(&id.as_str()));
        self.hidden.extend(
            ANDROID_MAJOR_SWITCHES
                .iter()
                .filter(|(key, _)| booleans.get(*key) == Some(&false))
                .map(|(_, id)| (*id).to_owned()),
        );
        self.hidden.extend(
            ANDROID_HIDDEN_KEYS
                .iter()
                .filter_map(|key| strings.get(*key))
                .flat_map(|value| split_ids(value)),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::HomeLayout;
    use crate::settings::store::AppSettings;
    use serde_json::json;
    use std::collections::HashMap;

    fn strings(entries: &[(&str, &str)]) -> HashMap<String, String> {
        entries
            .iter()
            .map(|(key, value)| ((*key).into(), (*value).into()))
            .collect()
    }

    #[test]
    fn settings_without_a_layout_use_the_frontend_default() {
        let settings: AppSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(
            serde_json::to_value(&settings).unwrap()["homeLayout"],
            json!({ "order": {}, "hidden": ["my_playlists"] })
        );
    }

    #[test]
    fn a_saved_layout_round_trips() {
        let saved = json!({ "order": { "domestic": ["trending", "radar"] }, "hidden": [] });
        let mut settings: AppSettings =
            serde_json::from_value(json!({ "homeLayout": saved.clone() })).unwrap();
        settings.normalize();
        assert_eq!(
            serde_json::to_value(&settings).unwrap()["homeLayout"],
            saved
        );
    }

    #[test]
    fn a_malformed_layout_keeps_the_other_settings() {
        for malformed in [
            json!("radar"),
            json!(3),
            json!(null),
            json!({ "order": ["radar"] }),
            json!({ "hidden": [1] }),
        ] {
            let settings: AppSettings = serde_json::from_value(json!({
                "homeLayout": malformed, "defaultScreen": "library"
            }))
            .unwrap();
            assert_eq!(settings.home_layout, HomeLayout::default());
            assert_eq!(settings.default_screen, "library");
        }
    }

    #[test]
    fn android_home_settings_replace_the_shared_sections_only() {
        let mut layout = HomeLayout {
            order: [("radar".into(), vec!["radar_playlists".into()])].into(),
            hidden: vec!["recent".into(), "top_hot".into()],
        };
        layout.apply_android(
            &[
                ("home_card_trending".into(), true),
                ("home_card_bilibili".into(), false),
            ]
            .into(),
            &strings(&[
                (
                    "home_major_order",
                    "continue, trending,radar,recommended,bilibili",
                ),
                ("home_radar_order", ""),
                ("home_radar_hidden", "personal_radar"),
                ("international_home_feed_hidden", "artist,album"),
            ]),
        );
        assert_eq!(
            layout.order["domestic"],
            ["continue", "trending", "radar", "recommended", "bilibili"]
        );
        // Android 存空串表示默认顺序
        assert!(!layout.order.contains_key("radar"));
        assert_eq!(
            layout.hidden,
            ["recent", "bilibili", "personal_radar", "artist", "album"]
        );
    }

    #[test]
    fn a_backup_without_home_settings_keeps_the_local_layout() {
        let mut layout = HomeLayout {
            order: Default::default(),
            hidden: vec!["top_hot".into()],
        };
        let before = layout.clone();
        layout.apply_android(
            &[("bypass_proxy".into(), true)].into(),
            &strings(&[("audio_quality", "exhigh")]),
        );
        assert_eq!(layout, before);
    }
}
