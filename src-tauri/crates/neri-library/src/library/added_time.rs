//! 从平台歌单导入时沿用歌曲在那边的加入时间
//!
//! 歌单按加入时间从新到旧显示，云同步也按它重排，所以时间和先后必须一致。
//! 平台歌单可以手动拖动，两者常有对不上的地方，这时以先后为准

use neri_model::TrackInfo;

/// 让每一首都比下一首晚，尽量多的歌保持原来的时间；平台没给时间的写 0。
/// 一首的时间都没有时返回 None
///
/// 逐首往上或往下对齐的话，一首被拖动过的旧歌会带着整张歌单的时间一起变，
/// 所以先找出最长的一段本来就从新到旧的歌，其余的紧挨着它们放
pub fn newest_first_times(times: &[i64]) -> Option<Vec<i64>> {
    // 两首之间隔着几首，就至少要差几毫秒，中间的歌才放得下。加上位置后只要不变大就够
    let rank = |index: usize| times[index].saturating_add(index as i64);
    let mut ends: Vec<usize> = Vec::new();
    let mut previous = vec![None; times.len()];
    for index in (0..times.len()).filter(|index| times[*index] > 0) {
        let length = ends.partition_point(|end| rank(*end) >= rank(index));
        previous[index] = length.checked_sub(1).map(|shorter| ends[shorter]);
        match ends.get_mut(length) {
            Some(end) => *end = index,
            None => ends.push(index),
        }
    }

    let mut kept = *ends.last()?;
    let mut fitted = times.to_vec();
    for (time, earlier) in fitted[kept + 1..].iter_mut().zip(1..) {
        *time = times[kept].saturating_sub(earlier);
    }
    loop {
        let newer = previous[kept];
        let start = newer.map_or(0, |newer| newer + 1);
        for (time, later) in fitted[start..kept].iter_mut().rev().zip(1..) {
            *time = times[kept].saturating_add(later);
        }
        match newer {
            Some(newer) => kept = newer,
            None => return Some(fitted),
        }
    }
}

/// 把从新到旧排好的 `added` 按加入时间放进歌单，原有歌曲的先后和时间都不动
pub fn place_by_added_time(existing: Vec<TrackInfo>, added: Vec<TrackInfo>) -> Vec<TrackInfo> {
    let mut placed = Vec::with_capacity(existing.len() + added.len());
    let mut added = added.into_iter().peekable();
    for track in existing {
        while let Some(newer) = added.next_if(|new| new.added_at > track.added_at) {
            placed.push(newer);
        }
        placed.push(track);
    }
    placed.extend(added);
    placed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fitted(times: &[i64]) -> Vec<i64> {
        let fitted = newest_first_times(times).unwrap();
        assert!(
            fitted.windows(2).all(|pair| pair[0] > pair[1]),
            "{times:?} became {fitted:?}"
        );
        fitted
    }

    #[test]
    fn times_that_already_match_the_order_stay() {
        assert_eq!(fitted(&[900, 500, 100]), [900, 500, 100]);
        assert_eq!(fitted(&[900]), [900]);
    }

    #[test]
    fn a_dragged_song_does_not_take_the_others_along() {
        // 旧歌拖到最上面、新歌拖到最下面
        assert_eq!(fitted(&[100, 900, 800, 700]), [901, 900, 800, 700]);
        assert_eq!(fitted(&[900, 800, 700, 950]), [900, 800, 700, 699]);
        assert_eq!(fitted(&[900, 100, 800, 700]), [900, 801, 800, 700]);
    }

    #[test]
    fn songs_added_at_once_or_without_a_time_keep_their_place() {
        assert_eq!(fitted(&[500, 500, 500]), [502, 501, 500]);
        assert_eq!(
            fitted(&[0, 900, 0, 0, 500, 0]),
            [901, 900, 502, 501, 500, 499]
        );
        assert_eq!(newest_first_times(&[0, 0]), None);
        assert_eq!(newest_first_times(&[]), None);
    }

    #[test]
    fn neighbours_too_close_for_the_song_between_them_still_get_distinct_times() {
        fitted(&[502, 900, 501, 500]);
        fitted(&[1_001, 5, 1_000, 2_000, 999, 999, 3, 998]);
    }
}
