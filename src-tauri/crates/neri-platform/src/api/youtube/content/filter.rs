// 露骨内容与 MV 的识别和过滤（对齐 Android YouTubeCatalogFilter / YouTubeMusicParser.isMusicVideo）

use serde_json::Value;

use super::ContentPreferences;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentLabel {
    Explicit,
    MusicVideo,
    ExplicitMusicVideo,
}

impl ContentLabel {
    fn from_flags(explicit: bool, music_video: bool) -> Option<Self> {
        match (explicit, music_video) {
            (true, true) => Some(Self::ExplicitMusicVideo),
            (true, false) => Some(Self::Explicit),
            (false, true) => Some(Self::MusicVideo),
            (false, false) => None,
        }
    }

    pub fn explicit(self) -> bool {
        matches!(self, Self::Explicit | Self::ExplicitMusicVideo)
    }

    pub fn music_video(self) -> bool {
        matches!(self, Self::MusicVideo | Self::ExplicitMusicVideo)
    }
}

/// 带 MUSIC_EXPLICIT_BADGE 即露骨；ATV 是歌曲，OMV/UGC 是 MV，类型不明的卡片按副标题和是否可直接播放判断
pub fn content_label(renderer: &Value, known_video: bool, two_row: bool) -> Option<ContentLabel> {
    ContentLabel::from_flags(
        has_explicit_badge(renderer),
        known_video || is_music_video(renderer, two_row),
    )
}

/// 就地删掉被隐藏的卡片和列表行，其余节点（包括续页 token）原样保留；返回删掉的条数
pub fn filter_catalog_items(root: &mut Value, preferences: &ContentPreferences) -> usize {
    if !preferences.filters_anything() {
        return 0;
    }
    let mut removed = 0;
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        match node {
            Value::Object(object) => pending.extend(object.values_mut()),
            Value::Array(items) => {
                let before = items.len();
                items.retain(|item| match catalog_row(item) {
                    Some((renderer, two_row)) => {
                        !preferences.hides(content_label(renderer, false, two_row))
                    }
                    None => true,
                });
                removed += before - items.len();
                // 卡片本身不再往里找，与 Android 一致
                pending.extend(items.iter_mut().filter(|item| catalog_row(item).is_none()));
            }
            _ => {}
        }
    }
    removed
}

fn catalog_row(item: &Value) -> Option<(&Value, bool)> {
    if let Some(renderer) = item
        .get("musicTwoRowItemRenderer")
        .filter(|v| v.is_object())
    {
        return Some((renderer, true));
    }
    item.get("musicResponsiveListItemRenderer")
        .filter(|v| v.is_object())
        .map(|renderer| (renderer, false))
}

fn has_explicit_badge(renderer: &Value) -> bool {
    ["badges", "subtitleBadges"]
        .into_iter()
        .filter_map(|key| renderer.get(key).and_then(Value::as_array))
        .flatten()
        .any(|badge| {
            badge
                .pointer("/musicInlineBadgeRenderer/icon/iconType")
                .and_then(Value::as_str)
                == Some("MUSIC_EXPLICIT_BADGE")
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlayableType {
    Song,
    Video,
}

fn is_music_video(renderer: &Value, two_row: bool) -> bool {
    match playable_type(renderer) {
        Some(kind) => kind == PlayableType::Video,
        None => two_row && !two_row_video_id(renderer).is_empty(),
    }
}

/// musicVideoType 优先，其次是第二列或副标题开头的「歌曲 / 视频」（对齐 Android resolveSearchResultType）
fn playable_type(renderer: &Value) -> Option<PlayableType> {
    type_from_music_video_type(&music_video_type(renderer))
        .or_else(|| {
            text_parts(
                renderer.pointer("/flexColumns/1/musicResponsiveListItemFlexColumnRenderer/text"),
            )
            .first()
            .and_then(|label| type_from_label(label))
        })
        .or_else(|| {
            text_parts(renderer.get("subtitle"))
                .first()
                .and_then(|label| type_from_label(label))
        })
}

fn music_video_type(renderer: &Value) -> String {
    const CONFIG: &str =
        "/watchEndpoint/watchEndpointMusicSupportedConfigs/watchEndpointMusicConfig/musicVideoType";
    [
        format!("/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint{CONFIG}"),
        format!("/navigationEndpoint{CONFIG}"),
    ]
    .iter()
    .filter_map(|path| renderer.pointer(path).and_then(Value::as_str))
    .find(|value| !value.trim().is_empty())
    .unwrap_or_default()
    .to_ascii_uppercase()
}

fn type_from_music_video_type(value: &str) -> Option<PlayableType> {
    if value.contains("ATV") {
        Some(PlayableType::Song)
    } else if value.contains("OMV") || value.contains("UGC") {
        Some(PlayableType::Video)
    } else {
        None
    }
}

fn type_from_label(label: &str) -> Option<PlayableType> {
    let token: String = label
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| *c != ' ')
        .collect();
    match token.as_str() {
        "song" | "songs" | "歌曲" | "曲" => Some(PlayableType::Song),
        "video" | "videos" | "视频" | "mv" => Some(PlayableType::Video),
        _ => None,
    }
}

/// runs 逐段取文字并丢掉纯分隔符，没有 runs 时按 • · | 切 simpleText（对齐 Android extractTextParts）
fn text_parts(node: Option<&Value>) -> Vec<String> {
    let Some(node) = node else {
        return Vec::new();
    };
    if let Some(runs) = node.get("runs").and_then(Value::as_array) {
        return runs
            .iter()
            .filter_map(|run| run.get("text").and_then(Value::as_str))
            .map(str::trim)
            .filter(|text| !text.is_empty() && !text.chars().all(|c| "•·|".contains(c)))
            .map(str::to_owned)
            .collect();
    }
    node.get("simpleText")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .split(['•', '·', '|'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect()
}

/// 两行卡片能直接播放的视频 id（对齐 Android creatorTwoRowVideoId / extractTrackVideoId）
fn two_row_video_id(renderer: &Value) -> String {
    let direct = [
        "/navigationEndpoint/watchEndpoint/videoId",
        "/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId",
        "/playlistItemData/videoId",
    ]
    .into_iter()
    .filter_map(|path| renderer.pointer(path).and_then(Value::as_str));
    let title_runs = renderer
        .pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text/runs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|run| {
            run.pointer("/navigationEndpoint/watchEndpoint/videoId")
                .and_then(Value::as_str)
        });
    let menu = renderer
        .pointer("/menu/menuRenderer/items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(|item| {
            [
                "/menuNavigationItemRenderer/navigationEndpoint/watchEndpoint/videoId",
                "/menuServiceItemRenderer/serviceEndpoint/queueAddEndpoint/queueTarget/videoId",
                "/menuServiceItemRenderer/serviceEndpoint/queueAddEndpoint/queueTarget/onEmptyQueue/watchEndpoint/videoId",
            ]
            .into_iter()
            .filter_map(|path| item.pointer(path).and_then(Value::as_str))
        });
    direct
        .chain(title_runs)
        .chain(menu)
        .find(|id| !id.trim().is_empty())
        .unwrap_or_default()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn card(id: &str, kind: &str, explicit: bool) -> Value {
        let mut renderer = json!({
            "id": id,
            "navigationEndpoint": {"watchEndpoint": {"watchEndpointMusicSupportedConfigs": {
                "watchEndpointMusicConfig": {"musicVideoType": kind}}}}
        });
        if explicit {
            renderer["subtitleBadges"] = json!([{"musicInlineBadgeRenderer": {
                "icon": {"iconType": "MUSIC_EXPLICIT_BADGE"}}}]);
        }
        json!({"musicTwoRowItemRenderer": renderer})
    }

    fn visible(preferences: ContentPreferences) -> Vec<String> {
        let mut root = json!({"continuationContents": {"contents": [
            card("track", "MUSIC_VIDEO_TYPE_ATV", false),
            card("explicit", "MUSIC_VIDEO_TYPE_ATV", true),
            card("video", "MUSIC_VIDEO_TYPE_OMV", false),
            card("both", "MUSIC_VIDEO_TYPE_UGC", true),
            {"continuationItemRenderer": {}}
        ]}});
        filter_catalog_items(&mut root, &preferences);
        root.pointer("/continuationContents/contents")
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .map(|item| {
                item.pointer("/musicTwoRowItemRenderer/id")
                    .and_then(Value::as_str)
                    .unwrap_or("continuation")
                    .to_owned()
            })
            .collect()
    }

    fn prefs(hide_explicit: bool, hide_music_videos: bool) -> ContentPreferences {
        ContentPreferences {
            hide_explicit,
            hide_music_videos,
            ..ContentPreferences::new()
        }
    }

    /// 移植 Android YouTubeContentFilterTest.savedContentLabelsDistinguishTracksVideosAndExplicitBadges
    #[test]
    fn labels_distinguish_tracks_videos_and_explicit_badges() {
        let label = |kind: &str, explicit: bool| {
            content_label(
                &card("id", kind, explicit)["musicTwoRowItemRenderer"],
                false,
                false,
            )
        };
        assert_eq!(label("MUSIC_VIDEO_TYPE_ATV", false), None);
        assert_eq!(
            label("MUSIC_VIDEO_TYPE_ATV", true),
            Some(ContentLabel::Explicit)
        );
        assert_eq!(
            label("MUSIC_VIDEO_TYPE_OMV", false),
            Some(ContentLabel::MusicVideo)
        );
        assert_eq!(
            label("MUSIC_VIDEO_TYPE_UGC", true),
            Some(ContentLabel::ExplicitMusicVideo)
        );
    }

    /// 移植 Android badgesAndMusicVideoTypesAreIndependentAndNeverRemovePagination
    #[test]
    fn badges_and_video_types_are_independent_and_never_remove_pagination() {
        assert_eq!(
            visible(prefs(false, false)),
            ["track", "explicit", "video", "both", "continuation"]
        );
        assert_eq!(
            visible(prefs(true, false)),
            ["track", "video", "continuation"]
        );
        assert_eq!(
            visible(prefs(false, true)),
            ["track", "explicit", "continuation"]
        );
        assert_eq!(visible(prefs(true, true)), ["track", "continuation"]);
    }

    /// 移植 Android twoRowPlaybackCardsUseTheSameTypeForCreatorHomeAndFiltering
    #[test]
    fn two_row_cards_without_a_type_fall_back_to_their_subtitle_and_play_target() {
        let row = |title: &str, subtitle: &str, kind: &str| {
            let mut card = card(title, kind, false);
            let renderer = &mut card["musicTwoRowItemRenderer"];
            renderer["title"] = json!({"simpleText": title});
            renderer["subtitle"] = json!({"simpleText": subtitle});
            renderer["navigationEndpoint"]["watchEndpoint"]["videoId"] = json!(title);
            card
        };
        let mut root = json!({"contents": {"sectionListRenderer": {"contents": [{"gridRenderer": {
            "header": {"gridHeaderRenderer": {"title": {"simpleText": "Featured"}}},
            "items": [
                row("video", "Video · Artist", ""),
                row("fallback", "Artist", ""),
                row("song", "Song · Artist", ""),
                row("audio", "Video", "MUSIC_VIDEO_TYPE_ATV")
            ]
        }}]}}});
        let items = root
            .pointer("/contents/sectionListRenderer/contents/0/gridRenderer/items")
            .and_then(Value::as_array)
            .unwrap()
            .clone();
        let labels: Vec<_> = items
            .iter()
            .map(|item| content_label(&item["musicTwoRowItemRenderer"], false, true))
            .collect();
        assert_eq!(
            labels,
            [
                Some(ContentLabel::MusicVideo),
                Some(ContentLabel::MusicVideo),
                None,
                None
            ]
        );
        assert_eq!(filter_catalog_items(&mut root, &prefs(false, true)), 2);
        let titles: Vec<_> = root
            .pointer("/contents/sectionListRenderer/contents/0/gridRenderer/items")
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .filter_map(|item| item.pointer("/musicTwoRowItemRenderer/id")?.as_str())
            .collect();
        assert_eq!(titles, ["song", "audio"]);
    }

    /// 移植 Android filteredHomeGridKeepsItsVisibleTracksAndPageCursor
    #[test]
    fn filtered_grid_keeps_visible_rows_and_the_page_cursor() {
        let mut root = json!({"contents": {"sectionListRenderer": {"contents": [
            {"gridRenderer": {"items": [
                card("hidden", "MUSIC_VIDEO_TYPE_ATV", true),
                card("visible", "MUSIC_VIDEO_TYPE_ATV", false)
            ]}},
            {"continuationItemRenderer": {"continuationEndpoint": {"continuationCommand": {"token": "next"}}}}
        ]}}});
        assert_eq!(filter_catalog_items(&mut root, &prefs(true, false)), 1);
        let sections = &root["contents"]["sectionListRenderer"]["contents"];
        assert_eq!(
            sections[0]["gridRenderer"]["items"][0]["musicTwoRowItemRenderer"]["id"],
            "visible"
        );
        assert_eq!(
            sections[1]["continuationItemRenderer"]["continuationEndpoint"]["continuationCommand"]
                ["token"],
            "next"
        );
    }

    #[test]
    fn list_rows_use_their_second_column_and_never_guess_video_from_a_play_target() {
        let row = |label: &str| {
            json!({
                "playlistItemData": {"videoId": "v"},
                "flexColumns": [
                    {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Title"}]}}},
                    {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [
                        {"text": label}, {"text": " • "}, {"text": "Artist"}
                    ]}}}
                ]
            })
        };
        assert_eq!(
            content_label(&row("Video"), false, false),
            Some(ContentLabel::MusicVideo)
        );
        assert_eq!(content_label(&row("歌曲"), false, false), None);
        assert_eq!(content_label(&row("Artist"), false, false), None);
        assert_eq!(
            content_label(&row("Artist"), true, false),
            Some(ContentLabel::MusicVideo)
        );
    }

    #[test]
    fn nothing_is_touched_when_no_filter_is_enabled() {
        let original = json!({"items": [card("both", "MUSIC_VIDEO_TYPE_UGC", true)]});
        let mut root = original.clone();
        assert_eq!(filter_catalog_items(&mut root, &prefs(false, false)), 0);
        assert_eq!(root, original);
    }
}
