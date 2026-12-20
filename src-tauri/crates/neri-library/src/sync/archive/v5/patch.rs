//! 记录流的补丁：照抄、跳过、插入三种操作按顺序排列，总是直接作用于基线，不叠加成链
//!
//! 听一首歌只改几条记录，补丁只有几 KB；基线不动，其它设备也不必重新下载。

use std::collections::{hash_map::Entry, HashMap};

use super::super::wire::{self, invalid, Cursor};
use super::RECORD_FRAME_BYTES;
use neri_common::error::AppResult;

const MAGIC: &[u8; 8] = b"NPPTCH01";
const COPY: u64 = 0;
const SKIP: u64 = 1;
const ADD: u64 = 2;
/// 失配后向前寻找公共记录的范围，两侧分别计算；找不到就整段替换，由补丁大小决定是否重写基线
const WINDOW: usize = 4096;
const WINDOW_BYTES: usize = 4 * 1024 * 1024;

/// 一条完整记录（类型、长度、内容），比较和补丁都以整条为单位
fn frame<'a>(input: &mut Cursor<'a>) -> AppResult<&'a [u8]> {
    let header = input.peek(RECORD_FRAME_BYTES)?;
    let size = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
    if size > wire::MAX_RECORD_BYTES {
        return Err(invalid("record exceeds budget"));
    }
    input.bytes(RECORD_FRAME_BYTES + size)
}

fn frames(records: &[u8]) -> AppResult<Vec<&[u8]>> {
    let mut input = Cursor::new(records);
    let mut frames = Vec::new();
    while input.remaining() > 0 {
        frames.push(frame(&mut input)?);
    }
    Ok(frames)
}

/// 按补丁还原记录流；基线和补丁必须恰好用完，`maximum` 是清单声明的结果大小
pub(super) fn apply(
    base: &[u8],
    base_records: u64,
    patch: &[u8],
    maximum: usize,
) -> AppResult<Vec<u8>> {
    let mut base = Cursor::new(base);
    let mut patch = Cursor::new(patch);
    if patch.bytes(MAGIC.len())? != MAGIC {
        return Err(invalid("unknown patch version"));
    }
    let mut unused = base_records;
    let mut output = Vec::with_capacity(maximum);
    while patch.remaining() > 0 {
        let operation = patch.number()?;
        let count = operation >> 2;
        if count == 0 || operation & 3 > ADD {
            return Err(invalid("invalid patch operation"));
        }
        if operation & 3 != ADD {
            unused = unused
                .checked_sub(count)
                .ok_or_else(|| invalid("patch refers to missing records"))?;
        }
        for _ in 0..count {
            let record = match operation & 3 {
                ADD => frame(&mut patch)?,
                _ => frame(&mut base)?,
            };
            if operation & 3 == SKIP {
                continue;
            }
            if record.len() > maximum - output.len() {
                return Err(invalid("patched records exceed budget"));
            }
            output.extend_from_slice(record);
        }
    }
    if unused != 0 {
        return Err(invalid("patch leaves unused records"));
    }
    base.finish()?;
    Ok(output)
}

/// 从基线到新记录的补丁；超过 `maximum` 说明改动太大，返回空值，由调用方重写基线
pub(super) fn diff(base: &[u8], next: &[u8], maximum: usize) -> AppResult<Option<Vec<u8>>> {
    let (base, next) = (frames(base)?, frames(next)?);
    let mut window = Window::new(&base, &next);
    let mut output = MAGIC.to_vec();
    let (mut old, mut new) = (0, 0);
    while old < base.len() || new < next.len() {
        let same = base[old..]
            .iter()
            .zip(&next[new..])
            .take_while(|(left, right)| left == right)
            .count();
        operation(&mut output, COPY, same);
        old += same;
        new += same;
        let (skipped, added) = window.nearest_common(old, new);
        operation(&mut output, SKIP, skipped);
        operation(&mut output, ADD, added);
        // 零散的删除只产生照抄和跳过，同样要在超出上限时停下
        if output.len() > maximum {
            return Ok(None);
        }
        for record in &next[new..new + added] {
            output.extend_from_slice(record);
            if output.len() > maximum {
                return Ok(None);
            }
        }
        old += skipped;
        new += added;
    }
    Ok((output.len() <= maximum).then_some(output))
}

/// 前瞻范围，随比较位置向前滑动；每条记录只进出一次，改动再多也不会反复重数同一段
#[derive(Default)]
struct Range {
    start: usize,
    end: usize,
    bytes: usize,
}

impl Range {
    fn advance(&mut self, records: &[&[u8]], start: usize) {
        for record in &records[self.start..start.min(self.end)] {
            self.bytes -= record.len();
        }
        self.start = start;
        self.end = self.end.max(start);
        while self.end < records.len() && self.end - start < WINDOW && self.bytes < WINDOW_BYTES {
            self.bytes += records[self.end].len();
            self.end += 1;
        }
    }
}

fn operation(output: &mut Vec<u8>, kind: u64, count: usize) {
    if count > 0 {
        wire::number(output, (count as u64) << 2 | kind);
    }
}

/// 基线前方的记录到位置的索引，失配时才建立，随比较位置向前推进
struct Window<'a> {
    base: &'a [&'a [u8]],
    next: &'a [&'a [u8]],
    ahead: Range,
    wanted: Range,
    /// 每种内容最近一次可用的位置，以及范围内最后一次出现的位置
    positions: HashMap<&'a [u8], (usize, usize)>,
    /// 内容相同的记录很少，只有它们才记下后面一次出现在哪里
    repeats: HashMap<usize, usize>,
}

impl<'a> Window<'a> {
    fn new(base: &'a [&'a [u8]], next: &'a [&'a [u8]]) -> Self {
        Self {
            base,
            next,
            ahead: Range::default(),
            wanted: Range::default(),
            positions: HashMap::new(),
            repeats: HashMap::new(),
        }
    }

    /// 跳过与插入之和最小的公共记录；范围内没有公共记录时返回整个范围
    fn nearest_common(&mut self, old: usize, new: usize) -> (usize, usize) {
        self.advance(old);
        self.wanted.advance(self.next, new);
        let next = &self.next[new..self.wanted.end];
        let mut best = (self.ahead.end - old, next.len());
        let mut distance = usize::MAX;
        for (added, record) in next.iter().enumerate() {
            if added >= distance {
                break;
            }
            let Some(position) = self.position(record, old) else {
                continue;
            };
            let skipped = position - old;
            if skipped + added < distance {
                distance = skipped + added;
                best = (skipped, added);
            }
        }
        best
    }

    /// 同样内容在 `old` 及之后第一次出现的位置；走过的不能再用，改指向下一次出现
    fn position(&mut self, record: &[u8], old: usize) -> Option<usize> {
        let (first, _) = self.positions.get_mut(record)?;
        while *first < old {
            *first = *self.repeats.get(first)?;
        }
        Some(*first)
    }

    /// 把范围推进到 `old` 之后，索引新进入范围的记录
    fn advance(&mut self, old: usize) {
        let indexed = self.ahead.end.max(old);
        self.ahead.advance(self.base, old);
        for position in indexed..self.ahead.end {
            match self.positions.entry(self.base[position]) {
                Entry::Vacant(entry) => {
                    entry.insert((position, position));
                }
                Entry::Occupied(mut entry) => {
                    let (_, last) = entry.get_mut();
                    self.repeats.insert(*last, position);
                    *last = position;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(text: &str) -> Vec<u8> {
        let mut output = vec![6];
        output.extend_from_slice(&(text.len() as u32).to_be_bytes());
        output.extend_from_slice(text.as_bytes());
        output
    }

    fn records<T: AsRef<str>>(items: &[T]) -> Vec<u8> {
        items
            .iter()
            .flat_map(|item| record(item.as_ref()))
            .collect()
    }

    fn patched(operations: &[(u64, &[&str])]) -> Vec<u8> {
        let mut output = MAGIC.to_vec();
        for (kind, items) in operations {
            operation(&mut output, *kind, items.len());
            if *kind == ADD {
                output.extend(records(items));
            }
        }
        output
    }

    /// 基线的条数由清单声明，这里按实际条数传入
    fn applied(base: &[u8], patch: &[u8], maximum: usize) -> AppResult<Vec<u8>> {
        apply(base, frames(base).unwrap().len() as u64, patch, maximum)
    }

    fn numbered(range: std::ops::Range<usize>) -> Vec<String> {
        range.map(|index| format!("记录 {index}")).collect()
    }

    fn round_trip(base: &[String], next: &[String]) -> usize {
        let (base, next) = (records(base), records(next));
        let patch = diff(&base, &next, usize::MAX).unwrap().unwrap();
        assert!(applied(&base, &patch, next.len()).unwrap() == next);
        patch.len()
    }

    #[test]
    fn small_edits_anywhere_produce_small_patches() {
        let base = numbered(0..20_000);
        assert_eq!(round_trip(&base, &base), MAGIC.len() + 3);

        let mut edited = base.clone();
        edited.insert(0, "新的最近播放".into());
        edited[9_000] = "改过的统计".into();
        edited.remove(15_000);
        edited.push("末尾的新歌词".into());
        assert!(round_trip(&base, &edited) < 200);

        let mut moved = base.clone();
        let song = moved.remove(10_000);
        moved.insert(9_000, song);
        assert!(round_trip(&base, &moved) < 100);

        // 整段删除和整段插入都在前瞻范围内
        let mut shifted = base.clone();
        shifted.drain(500..4_000);
        assert!(round_trip(&base, &shifted) < 50);
        assert!(round_trip(&shifted, &base) < 80_000);
    }

    /// 隔条删除和隔条插入：下一条公共记录总在旁边，补丁只有照抄、跳过和插入的内容
    #[test]
    fn scattered_changes_stay_small_and_stop_at_the_limit() {
        let base = numbered(0..20_000);
        let halved: Vec<_> = base.iter().step_by(2).cloned().collect();
        let deletions = MAGIC.len() + base.len();
        assert_eq!(round_trip(&base, &halved), deletions);
        round_trip(&halved, &base);
        let (base, halved) = (records(&base), records(&halved));
        assert!(diff(&base, &halved, deletions).unwrap().is_some());
        for maximum in [deletions - 1, deletions / 2, MAGIC.len()] {
            assert!(diff(&base, &halved, maximum).unwrap().is_none());
        }
    }

    /// 同一首歌在两个歌单里是两条相同的记录，前一条走过之后还要找得到后一条
    #[test]
    fn a_repeated_record_is_still_found_after_its_first_copy() {
        let base = records(&["旧", "同", "间隔", "同", "尾"]);
        let next = records(&["新", "同", "改", "同", "尾"]);
        let patch = diff(&base, &next, usize::MAX).unwrap().unwrap();
        let expected = patched(&[
            (SKIP, &["旧"]),
            (ADD, &["新"]),
            (COPY, &["同"]),
            (SKIP, &["间隔"]),
            (ADD, &["改"]),
            (COPY, &["同", "尾"]),
        ]);
        assert_eq!(patch, expected);
    }

    #[test]
    fn unrelated_repeated_and_empty_streams_still_restore_exactly() {
        let base = numbered(0..9_000);
        round_trip(&base, &numbered(50_000..62_000));
        round_trip(&base, &[]);
        round_trip(&[], &base);
        round_trip(&[], &[]);
        let repeated: Vec<String> = "ABCABCX"
            .repeat(1_000)
            .chars()
            .map(|letter| letter.to_string())
            .collect();
        let mut longer = vec!["B".to_string(), "C".into()];
        longer.extend(repeated.iter().cloned());
        round_trip(&repeated, &longer);
        round_trip(&longer, &repeated);
    }

    #[test]
    fn a_large_change_asks_for_a_new_base() {
        let base = records(&numbered(0..100));
        let next = records(&numbered(100..200));
        assert!(diff(&base, &next, 500).unwrap().is_none());
        let patch = diff(&base, &next, usize::MAX).unwrap().unwrap();
        assert!(diff(&base, &next, patch.len()).unwrap().is_some());
        assert!(diff(&base, &next, patch.len() - 1).unwrap().is_none());
    }

    #[test]
    fn adjacent_operations_of_one_kind_are_accepted() {
        let base = records(&["一", "二", "三", "四"]);
        let patch = patched(&[
            (COPY, &["一"]),
            (COPY, &["二"]),
            (ADD, &["新"]),
            (ADD, &["再新"]),
            (SKIP, &["三"]),
            (SKIP, &["四"]),
        ]);
        let expected = records(&["一", "二", "新", "再新"]);
        assert!(applied(&base, &patch, expected.len()).unwrap() == expected);
    }

    #[test]
    fn forged_patches_are_rejected() {
        let base = records(&["一", "二"]);
        let with = |raw: &[u8]| [MAGIC.as_slice(), raw].concat();
        let copy_all = (2 << 2) as u8;
        assert!(applied(&base, &with(&[copy_all]), base.len()).is_ok());
        for wrong_count in [0, 1, 3] {
            assert!(apply(&base, wrong_count, &with(&[copy_all]), base.len()).is_err());
        }
        for (name, patch) in [
            ("magic", b"NPPTCH02\x08".to_vec()),
            ("no magic", Vec::new()),
            ("unused base", with(&[4])),
            ("missing base", with(&[12])),
            ("zero count", with(&[0, copy_all])),
            ("unknown operation", with(&[copy_all, 7])),
            ("noncanonical count", with(&[0x88, 0])),
            ("truncated count", with(&[0x88])),
            ("overflow", with(&[0xff; 11])),
            ("missing record", with(&[copy_all, 6])),
            ("truncated record", with(&[copy_all, 6, 6, 0, 0, 0, 9, 1])),
            (
                "negative record size",
                with(&[copy_all, 6, 6, 0xff, 0xff, 0xff, 0xff]),
            ),
        ] {
            assert!(applied(&base, &patch, 1 << 20).is_err(), "{name}");
        }
        assert!(applied(&base, &with(&[copy_all]), base.len() - 1).is_err());
    }
}
