//! 主窗口标题跟随当前歌曲（#85）：任务栏、Alt+Tab 和 Linux 窗口列表里直接看到在放什么，
//! 没有歌曲时恢复应用名。暂停时保留歌名，换歌途中播放状态短暂翻转也不会让标题来回闪

use parking_lot::Mutex;
use tauri::{AppHandle, Manager, Runtime, WebviewWindow};

const APP_NAME: &str = "NeriPlayer";
/// Windows 任务栏和窗口列表都会自己截断，这里只防止异常长的元数据拖慢窗口管理器
const MAX_CHARS: usize = 160;

static STATE: Mutex<TitleState> = Mutex::new(TitleState { sent: None });

struct TitleState {
    /// 最近一次成功设置的标题，相同内容不再打扰窗口系统
    sent: Option<String>,
}

/// 由托盘快照的歌名和歌手拼出窗口标题；控制字符、换行都折叠成空格
pub fn title_for(track: Option<(&str, &str)>) -> String {
    let clean = |text: &str| {
        text.split(|character: char| character.is_control() || character.is_whitespace())
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let Some((title, artist)) = track else {
        return APP_NAME.into();
    };
    let title = clean(title);
    let artist = clean(artist);
    let line = match (title.is_empty(), artist.is_empty()) {
        (true, _) => return APP_NAME.into(),
        (false, true) => title,
        (false, false) => format!("{title} - {artist}"),
    };
    if line.chars().count() <= MAX_CHARS {
        return line;
    }
    let mut truncated: String = line.chars().take(MAX_CHARS - 1).collect();
    truncated.push('…');
    truncated
}

/// 前端每次发布托盘快照时调用；托盘建不出来（Linux 缺 AppIndicator）也照样更新标题
pub fn update<R: Runtime>(app: &AppHandle<R>, track: Option<(&str, &str)>) {
    let title = title_for(track);
    let mut state = STATE.lock();
    if state.sent.as_deref() == Some(title.as_str()) {
        return;
    }
    // 主窗口按需创建，还没建好时不记下，下一次快照再设
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    match window.set_title(&title) {
        Ok(()) => state.sent = Some(title),
        Err(error) => log::warn!(target: "window", "window title not updated: {error}"),
    }
}

/// 轻量模式重建的主窗口带的是配置里的默认标题：补上最近一次的标题，否则同一首歌会被当成已经设过
pub fn restore<R: Runtime>(window: &WebviewWindow<R>) {
    let mut state = STATE.lock();
    let Some(title) = state.sent.as_deref() else {
        return;
    };
    if let Err(error) = window.set_title(title) {
        log::warn!(target: "window", "window title not restored: {error}");
        // 没设上就忘掉，页面下一次快照再设
        state.sent = None;
    }
}

#[cfg(test)]
mod tests {
    use super::title_for;

    #[test]
    fn titles_name_the_song_and_artist_or_fall_back_to_the_app() {
        assert_eq!(title_for(None), "NeriPlayer");
        assert_eq!(title_for(Some(("  ", "Artist"))), "NeriPlayer");
        assert_eq!(title_for(Some(("Song", ""))), "Song");
        assert_eq!(title_for(Some(("Song", "Artist"))), "Song - Artist");
    }

    #[test]
    fn control_characters_and_newlines_collapse_to_single_spaces() {
        assert_eq!(
            title_for(Some(("Line one\nline\ttwo\0", " A  B "))),
            "Line one line two - A B"
        );
    }

    #[test]
    fn very_long_titles_are_cut_on_character_boundaries() {
        let title = title_for(Some((&"歌".repeat(400), "")));
        assert_eq!(title.chars().count(), super::MAX_CHARS);
        assert!(title.ends_with('…'));
    }
}
