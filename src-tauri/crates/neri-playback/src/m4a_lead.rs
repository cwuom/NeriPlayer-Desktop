//! M4A 里写明的编码空白。编码器会在录音前面加一小段空白，symphonia 从第一个解码出来的样本数起，
//! 不看文件里写的长度；局域网房间要求从录音本身的开头数起（与 Android 一致），要靠这里读出来

use std::io::{self, Read, Seek, SeekFrom};
use std::time::Duration;

/// moov 只有样本表，几小时的录音也不会到这么大
const MAX_MOOV_BYTES: u64 = 64 * 1024 * 1024;
const GAPLESS_TAG: &[u8] = b"iTunSMPB";

struct Atom<'a> {
    kind: [u8; 4],
    body: &'a [u8],
}

struct Atoms<'a>(&'a [u8]);

impl<'a> Iterator for Atoms<'a> {
    type Item = Atom<'a>;

    fn next(&mut self) -> Option<Atom<'a>> {
        let size = be_u32(self.0, 0)?;
        let kind = self.0.get(4..8)?.try_into().ok()?;
        let end = match size {
            0 => self.0.len(),
            _ => usize::try_from(size).ok()?,
        };
        let body = self.0.get(8..end)?;
        self.0 = &self.0[end..];
        Some(Atom { kind, body })
    }
}

fn be_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let bytes = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes(bytes.try_into().ok()?))
}

fn be_u64(bytes: &[u8], at: usize) -> Option<u64> {
    let bytes = bytes.get(at..at.checked_add(8)?)?;
    Some(u64::from_be_bytes(bytes.try_into().ok()?))
}

fn child<'a>(body: &'a [u8], path: &[&[u8; 4]]) -> Option<&'a [u8]> {
    path.iter().try_fold(body, |body, kind| {
        Atoms(body)
            .find(|atom| atom.kind == **kind)
            .map(|atom| atom.body)
    })
}

/// 录音本身从解码后的第几秒开始；不是 AAC 的 M4A，或者文件没有写明时为 0
pub(crate) fn stated_lead(
    input: &mut (impl Read + Seek),
    sample_rate: u32,
) -> io::Result<Duration> {
    let Some(moov) = read_moov(input)? else {
        return Ok(Duration::ZERO);
    };
    let seconds = Atoms(&moov)
        .filter(|atom| &atom.kind == b"trak")
        .find(|track| is_aac(track.body))
        .and_then(|track| track_lead(track.body, &moov, sample_rate));
    Ok(seconds
        .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
        .unwrap_or(Duration::ZERO))
}

fn read_moov(input: &mut (impl Read + Seek)) -> io::Result<Option<Vec<u8>>> {
    let mut start = 0u64;
    loop {
        input.seek(SeekFrom::Start(start))?;
        let mut header = Vec::with_capacity(16);
        input.take(16).read_to_end(&mut header)?;
        let (Some(size), Some(kind)) = (be_u32(&header, 0), header.get(4..8)) else {
            return Ok(None);
        };
        if start == 0 && kind != b"ftyp" {
            return Ok(None);
        }
        let (size, header_len) = match size {
            1 => (be_u64(&header, 8).unwrap_or(0), 16),
            size => (u64::from(size), 8),
        };
        let Some(length) = size.checked_sub(header_len) else {
            return Ok(None);
        };
        if kind == b"moov" {
            if length > MAX_MOOV_BYTES {
                return Ok(None);
            }
            input.seek(SeekFrom::Start(start + header_len))?;
            let mut moov = Vec::new();
            input.take(length).read_to_end(&mut moov)?;
            return Ok(Some(moov));
        }
        let Some(next) = start.checked_add(size) else {
            return Ok(None);
        };
        start = next;
    }
}

fn is_aac(track: &[u8]) -> bool {
    // stsd 前 8 字节是版本、标志和条目数
    child(track, &[b"mdia", b"minf", b"stbl", b"stsd"])
        .and_then(|stsd| Atoms(stsd.get(8..)?).next())
        .is_some_and(|entry| &entry.kind == b"mp4a")
}

/// 编辑表写明从第几秒开始放时以它为准，从 0 开始放时看 iTunes 的标记。
/// 先空一段再放、拼接几段的不是编码空白
fn track_lead(track: &[u8], moov: &[u8], sample_rate: u32) -> Option<f64> {
    let Some(edits) = child(track, &[b"edts", b"elst"]) else {
        return gapless_tag_lead(moov, sample_rate);
    };
    if be_u32(edits, 4)? != 1 {
        return None;
    }
    let media_time = match edits.first()? {
        1 => be_u64(edits, 16)?.cast_signed(),
        _ => i64::from(be_u32(edits, 12)?.cast_signed()),
    };
    if media_time == 0 {
        return gapless_tag_lead(moov, sample_rate);
    }
    let header = child(track, &[b"mdia", b"mdhd"])?;
    let timescale = be_u32(header, if header.first()? == &1 { 20 } else { 12 })?;
    (media_time > 0 && timescale > 0).then(|| media_time as f64 / f64::from(timescale))
}

/// iTunes 的写法：` 00000000 <开头的空白> <结尾的空白> ……`，按输出采样率计
fn gapless_tag_lead(moov: &[u8], sample_rate: u32) -> Option<f64> {
    let meta = child(moov, &[b"udta", b"meta"])?;
    let tags = child(meta.get(4..)?, &[b"ilst"])?;
    let item = Atoms(tags).find(|atom| {
        &atom.kind == b"----"
            && child(atom.body, &[b"name"]).and_then(|name| name.get(4..)) == Some(GAPLESS_TAG)
    })?;
    let text =
        child(item.body, &[b"data"]).and_then(|data| std::str::from_utf8(data.get(8..)?).ok())?;
    let samples = u32::from_str_radix(text.split_ascii_whitespace().nth(1)?, 16).ok()?;
    (samples > 0 && sample_rate > 0).then(|| f64::from(samples) / f64::from(sample_rate))
}

#[cfg(test)]
mod tests {
    use super::stated_lead;
    use std::io::Cursor;
    use std::time::Duration;

    const EDIT_LIST: &[u8] = include_bytes!("fixtures/m4a/aac-onset-edit-list.m4a");
    const GAPLESS_TAG: &[u8] = include_bytes!("fixtures/m4a/aac-onset-itunsmpb.m4a");

    fn lead(file: &[u8]) -> Duration {
        stated_lead(&mut Cursor::new(file), 44_100).expect("memory never fails")
    }

    fn samples(count: u32) -> Duration {
        Duration::from_secs_f64(f64::from(count) / 44_100.0)
    }

    /// 改掉一处内容，长度不变
    fn with(file: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
        assert_eq!(from.len(), to.len());
        let at = file
            .windows(from.len())
            .position(|window| window == from)
            .expect("the fixture contains it");
        let mut changed = file.to_vec();
        changed[at..at + to.len()].copy_from_slice(to);
        changed
    }

    #[test]
    fn reads_the_blank_an_edit_list_or_an_itunes_tag_states() {
        assert_eq!(lead(EDIT_LIST), samples(1_024));
        assert_eq!(lead(GAPLESS_TAG), samples(2_112));
    }

    #[test]
    fn files_that_state_nothing_have_no_lead() {
        assert_eq!(lead(&with(EDIT_LIST, b"edts", b"free")), Duration::ZERO);
        assert_eq!(
            lead(&with(GAPLESS_TAG, b"iTunSMPB", b"iTunNORM")),
            Duration::ZERO
        );
        // 先空一段再放：时间往后挪，不是编码空白
        let empty_edit = [0, 0, 4, 0, 0, 1, 0, 0];
        let delayed = with(
            EDIT_LIST,
            &empty_edit,
            &[0xff, 0xff, 0xff, 0xff, 0, 1, 0, 0],
        );
        assert_eq!(lead(&delayed), Duration::ZERO);
        let from_zero = with(EDIT_LIST, &empty_edit, &[0, 0, 0, 0, 0, 1, 0, 0]);
        assert_eq!(lead(&from_zero), Duration::ZERO);
        // ALAC 由 FFmpeg 解码，它自己会裁
        assert_eq!(lead(&with(EDIT_LIST, b"mp4a", b"alac")), Duration::ZERO);
    }

    #[test]
    fn other_and_damaged_files_have_no_lead() {
        assert_eq!(lead(b""), Duration::ZERO);
        assert_eq!(
            lead(include_bytes!("fixtures/ffmpeg/mp3-stereo-1s.mp3")),
            Duration::ZERO
        );
        for length in 0..EDIT_LIST.len() {
            let found = lead(&EDIT_LIST[..length]);
            assert!(
                found == Duration::ZERO || found == samples(1_024),
                "{length}"
            );
        }
        for at in 0..EDIT_LIST.len().min(900) {
            let mut damaged = EDIT_LIST.to_vec();
            damaged[at] = 0xff;
            lead(&damaged);
        }
    }
}
