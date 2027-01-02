//! 界面推来的曲目，连同各自属于哪次播放请求。
//! 界面一选歌就推来新曲目，引擎装好之前放的仍是上一首，两边要按请求号才对得上

use std::collections::VecDeque;

use super::MediaMetadataMirror;

/// 装载期间连续换歌会积下几首还没轮到的，心跳每次都会清掉用不到的
const MAX_PENDING: usize = 32;

#[derive(Default)]
pub struct PublishedTracks {
    /// 请求号从小到大，最后一首是界面选中的
    entries: VecDeque<(u64, MediaMetadataMirror)>,
}

impl PublishedTracks {
    pub fn publish(&mut self, request: u64, track: MediaMetadataMirror) {
        // 重新装载同一首歌期间改了显示的文字，正在放的那一份也要跟着改
        for (_, known) in &mut self.entries {
            if known.id == track.id {
                known.clone_from(&track);
            }
        }
        self.entries.retain(|(known, _)| *known < request);
        self.entries.push_back((request, track));
        if self.entries.len() > MAX_PENDING {
            // 最前面那首可能还在放，丢掉它后面最旧的
            self.entries.remove(1);
        }
    }

    /// 界面选中的曲目
    pub fn latest(&self) -> Option<&MediaMetadataMirror> {
        self.entries.back().map(|(_, track)| track)
    }

    pub fn latest_mut(&mut self) -> Option<&mut MediaMetadataMirror> {
        self.entries.back_mut().map(|(_, track)| track)
    }

    /// 引擎装着 `loaded` 这次请求时放的是哪首。重新装载不一定再推一次曲目，沿用之前最近的一首
    pub fn audible(&mut self, loaded: u64) -> Option<&MediaMetadataMirror> {
        while self
            .entries
            .get(1)
            .is_some_and(|(request, _)| *request <= loaded)
        {
            self.entries.pop_front();
        }
        self.entries
            .front()
            .filter(|(request, _)| *request <= loaded)
            .map(|(_, track)| track)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str, title: &str) -> MediaMetadataMirror {
        MediaMetadataMirror {
            id: id.into(),
            title: title.into(),
            ..MediaMetadataMirror::default()
        }
    }

    fn published(tracks: &[(u64, &str)]) -> PublishedTracks {
        let mut all = PublishedTracks::default();
        for (request, id) in tracks {
            all.publish(*request, track(id, id));
        }
        all
    }

    fn audible(tracks: &mut PublishedTracks, loaded: u64) -> Option<String> {
        tracks.audible(loaded).map(|track| track.title.clone())
    }

    #[test]
    fn a_track_is_audible_only_once_its_request_is_loaded() {
        let mut tracks = published(&[(1, "a"), (2, "b")]);
        assert_eq!(
            tracks.latest().map(|track| track.id.as_str()),
            Some("b"),
            "the system controls show the chosen track at once"
        );
        // 装载慢或失败时一直是上一首
        assert_eq!(audible(&mut tracks, 1).as_deref(), Some("a"));
        assert_eq!(audible(&mut tracks, 1).as_deref(), Some("a"));
        assert_eq!(audible(&mut tracks, 2).as_deref(), Some("b"));
    }

    #[test]
    fn a_track_loaded_and_replaced_between_heartbeats_is_still_known() {
        // 心跳只见过 a，b 装好后马上又选了 c
        let mut tracks = published(&[(1, "a")]);
        assert_eq!(audible(&mut tracks, 1).as_deref(), Some("a"));
        tracks.publish(2, track("b", "b"));
        tracks.publish(3, track("c", "c"));
        assert_eq!(audible(&mut tracks, 2).as_deref(), Some("b"));
        assert_eq!(audible(&mut tracks, 3).as_deref(), Some("c"));
    }

    #[test]
    fn a_reload_without_a_new_track_keeps_the_current_one() {
        let mut tracks = published(&[(1, "a")]);
        assert_eq!(audible(&mut tracks, 5).as_deref(), Some("a"));
    }

    #[test]
    fn new_text_reaches_the_copy_that_is_playing() {
        let mut tracks = published(&[(1, "a")]);
        tracks.publish(2, track("a", "A2"));
        assert_eq!(audible(&mut tracks, 1).as_deref(), Some("A2"));
    }

    #[test]
    fn an_unknown_earlier_track_is_not_named_after_a_later_one() {
        let mut tracks = published(&[(7, "b")]);
        assert_eq!(audible(&mut tracks, 6), None);
    }

    #[test]
    fn skipping_through_many_tracks_stays_bounded_and_keeps_the_playing_one() {
        let mut tracks = published(&[(1, "a")]);
        for request in 2..200 {
            tracks.publish(request, track("skipped", "skipped"));
        }
        assert_eq!(tracks.entries.len(), MAX_PENDING);
        assert_eq!(audible(&mut tracks, 1).as_deref(), Some("a"));
    }
}
