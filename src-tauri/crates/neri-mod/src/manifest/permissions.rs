use serde::{Deserialize, Serialize};

/// 展示权限时的提醒强度，不影响核对规则
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Risk {
    Low,
    Medium,
    High,
}

macro_rules! permissions {
    ($($name:ident = $id:literal, $risk:ident;)*) => {
        /// 模组能申请的全部权限。标识写在脚本头部，也存进授权记录，和 Android 端相同，不能改名。
        /// 没有列在这里的能力（账号凭据、文件、其他模组的数据）对模组不存在，也就无从申请
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        pub enum Permission { $(#[serde(rename = $id)] $name),* }

        impl Permission {
            pub const ALL: &'static [Permission] = &[$(Permission::$name),*];

            pub fn id(self) -> &'static str {
                match self { $(Permission::$name => $id),* }
            }

            pub fn risk(self) -> Risk {
                match self { $(Permission::$name => Risk::$risk),* }
            }
        }
    };
}

permissions! {
    Network = "network", Medium;
    LocalNetwork = "network.lan", High;
    Storage = "storage", Low;
    Source = "source", Medium;
    Account = "account", High;
    PlayerRead = "player.read", Medium;
    AudioRead = "audio.read", Medium;
    PlayerControl = "player.control", Medium;
    PlaybackModify = "playback.modify", High;
    AudioEffects = "audio.effects", Medium;
    LyricsModify = "lyrics.modify", Low;
    SearchModify = "search.modify", Medium;
    ListsModify = "lists.modify", Medium;
    MetadataModify = "metadata.modify", Medium;
    Downloads = "downloads", Medium;
    LibraryRead = "library.read", Medium;
    LibraryWrite = "library.write", High;
    PlatformRead = "platform.read", High;
    PlatformWrite = "platform.write", High;
    Server = "server", High;
    LanServer = "server.lan", High;
    Menu = "ui.menu", Low;
    Toast = "ui.toast", Low;
    Dialog = "ui.dialog", Low;
    Share = "ui.share", Medium;
    Background = "ui.background", Low;
    Effect = "ui.effect", Low;
    Icon = "ui.icon", Low;
    Theme = "ui.theme", Low;
    Text = "ui.text", High;
    HistoryRead = "history.read", High;
    DownloadsRead = "downloads.read", Medium;
    DownloadsWrite = "downloads.write", High;
    Vibrate = "ui.vibrate", Low;
    Sound = "ui.sound", Low;
    Volume = "player.volume", Medium;
    Device = "device.state", Low;
    HistoryModify = "history.modify", Low;
    Gesture = "ui.gesture", High;
    Page = "ui.page", Low;
    Bar = "ui.bar", Low;
    Home = "ui.home", High;
}

impl Permission {
    pub fn find(id: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|permission| permission.id() == id)
    }
}

/// 钩子与事件要求的权限，注册快照和每次派发都会核对。不认识的返回空
pub fn hook_permission(hook: &str) -> Option<Permission> {
    Some(match hook {
        "player.track" | "player.state" | "player.finished" | "player.completed"
        | "queue.changed" | "lyrics.line" | "lyrics.word" | "audio.analysis" | "player.error"
        | "player.seeked" | "player.mode" | "player.quality" | "output.changed"
        | "volume.changed" | "timer.changed" => Permission::PlayerRead,
        "playback.resolve" | "player.beforePlay" | "player.beforeNext" | "queue.transform"
        | "queue.ending" | "player.recover" | "playback.quality" | "playback.limited" => {
            Permission::PlaybackModify
        }
        "lyrics.load" => Permission::LyricsModify,
        "search.results" | "search.query" => Permission::SearchModify,
        "library.changed" | "library.favorite" => Permission::LibraryRead,
        "download.finished" | "download.before" | "download.tags" => Permission::Downloads,
        "playlist.load" | "recommend.results" => Permission::ListsModify,
        "cover.load" | "metadata.load" | "notification.text" => Permission::MetadataModify,
        "history.record" => Permission::HistoryModify,
        "share.text" => Permission::Share,
        "network.changed" | "power.changed" | "app.visible" | "app.theme" | "app.started" => {
            Permission::Device
        }
        _ => return None,
    })
}
