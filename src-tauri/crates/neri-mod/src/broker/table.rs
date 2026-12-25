//! 模组能提的请求：要什么权限、用户要不要刚点过它、算在哪一份次数里。
//! 没有写在这里的一律当作不认识

use serde_json::Value;

use crate::manifest::Permission;

/// 用户要不要在场
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Gate {
    /// 随时都行
    Open,
    /// 用户刚点过这个模组
    Tapped,
    /// 会停下来等用户回答，几件事要排队。`holds` 是里面有内容块的弹窗
    Asks { holds: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Count {
    Snackbars,
    Lookups(u32),
    Changes(u32),
    PlatformReads,
    HistoryReads,
}

pub(crate) struct Rule {
    pub(crate) permission: Option<Permission>,
    pub(crate) gate: Gate,
    pub(crate) count: Option<Count>,
}

/// 读一个歌单往往要分很多页
const LIST_COST: u32 = 10;
const CREATE_COST: u32 = 50;

fn songs(input: &Value) -> u32 {
    let count = input["songs"].as_array().map_or(1, Vec::len);
    u32::try_from(count).unwrap_or(u32::MAX).max(1)
}

/// 交给界面做的请求。在这里就能做完的不在里面
pub(crate) fn rule(operation: &str, input: &Value) -> Option<Rule> {
    let (permission, gate, count) = match operation {
        "ui.toast" => (Some(Permission::Toast), Gate::Open, None),
        "ui.snackbar" => (Some(Permission::Toast), Gate::Open, Some(Count::Snackbars)),
        // 打开的是应用自己的页面，什么也读不到；没有用户点它就不能打开，所以不另外要权限
        "ui.show" => (None, Gate::Tapped, None),
        "ui.dialog" => {
            let holds = input["page"].is_object();
            (Some(Permission::Dialog), Gate::Asks { holds }, None)
        }
        "ui.copy" | "ui.share" => (Some(Permission::Share), Gate::Tapped, None),
        "ui.open" => (Some(Permission::Share), Gate::Asks { holds: false }, None),
        "ui.openPage" => (Some(Permission::Page), Gate::Tapped, None),
        "page.show" | "page.update" | "page.back" => (Some(Permission::Page), Gate::Open, None),
        "ui.homeSections" => (Some(Permission::Home), Gate::Open, None),
        "player.current" | "player.queue" | "player.lyrics" => {
            (Some(Permission::PlayerRead), Gate::Open, None)
        }
        "player.play" | "player.pause" | "player.toggle" | "player.next" | "player.previous"
        | "player.seek" | "player.repeat" | "player.shuffle" | "player.speed"
        | "player.playSongs" | "player.enqueue" | "player.skipTo" | "player.startRadio"
        | "player.stopRadio" | "player.radio" => {
            (Some(Permission::PlayerControl), Gate::Open, None)
        }
        "player.volume" | "player.setVolume" => (Some(Permission::Volume), Gate::Open, None),
        "library.playlists" | "library.songs" | "library.isFavorite" | "library.saved"
        | "library.isSaved" | "library.savedSongs" => {
            (Some(Permission::LibraryRead), Gate::Open, None)
        }
        "library.setFavorite"
        | "library.create"
        | "library.add"
        | "library.remove"
        | "library.rename"
        | "library.reorder"
        | "library.save"
        | "library.unsave" => (Some(Permission::LibraryWrite), Gate::Open, None),
        "library.delete" => (Some(Permission::LibraryWrite), ASKS, None),
        "songs.closest" => (None, Gate::Open, None),
        "platform.list" | "platform.offers" => (Some(Permission::PlatformRead), Gate::Open, None),
        "platform.playlists" | "platform.songs" => (
            Some(Permission::PlatformRead),
            Gate::Open,
            Some(Count::Lookups(LIST_COST)),
        ),
        "platform.search" => (
            Some(Permission::PlatformRead),
            Gate::Open,
            Some(Count::Lookups(1)),
        ),
        "platform.match" => (
            Some(Permission::PlatformRead),
            Gate::Open,
            Some(Count::Lookups(songs(input))),
        ),
        "platform.collections"
        | "platform.tracks"
        | "platform.songsOf"
        | "platform.song"
        | "platform.lyrics" => (
            Some(Permission::PlatformRead),
            Gate::Open,
            Some(Count::PlatformReads),
        ),
        "platform.create" => (
            Some(Permission::PlatformWrite),
            Gate::Open,
            Some(Count::Changes(CREATE_COST)),
        ),
        "platform.add" => (
            Some(Permission::PlatformWrite),
            Gate::Open,
            Some(Count::Changes(songs(input))),
        ),
        // 删掉和取消喜欢没法撤销，每次都要用户在应用的窗口里点头
        "platform.remove" => (
            Some(Permission::PlatformWrite),
            ASKS,
            Some(Count::Changes(songs(input))),
        ),
        "platform.setLiked" => {
            let gate = if input["liked"] == Value::Bool(true) {
                Gate::Open
            } else {
                ASKS
            };
            (
                Some(Permission::PlatformWrite),
                gate,
                Some(Count::Changes(1)),
            )
        }
        "history.summary" | "history.records" | "history.songs" | "history.artists"
        | "history.albums" | "history.days" | "history.of" => (
            Some(Permission::HistoryRead),
            Gate::Open,
            Some(Count::HistoryReads),
        ),
        "downloads.list" | "downloads.has" => (Some(Permission::DownloadsRead), Gate::Open, None),
        "downloads.start" | "downloads.delete" => (Some(Permission::DownloadsWrite), ASKS, None),
        "audio.listenState" => (Some(Permission::AudioRead), Gate::Open, None),
        _ => return None,
    };
    Some(Rule {
        permission,
        gate,
        count,
    })
}

const ASKS: Gate = Gate::Asks { holds: false };
