// 逐曲歌词偏移记在哪个键下
import { resolveBiliVideoSkipCid } from '@/modules/playback/biliVideoSkip'

type KeyedTrack = { id?: string | null; album?: string; syncPayload?: Record<string, unknown> | null }

/** 区分到分 P 的曲目 id。同步回来的 B 站分 P 共用整个视频的 id，知道是哪一集时补上 cid，与本地歌单播放时的 id 一致 */
export function trackPartId(track: KeyedTrack | null | undefined): string {
  const id = (track?.id ?? '').trim()
  if (!track || !id.startsWith('bilibili:')) return id
  const cid = resolveBiliVideoSkipCid({ id, album: track.album, syncPayload: track.syncPayload })
  return cid ? `bilibili:${id.split(':')[1]}:${cid}` : id
}

/**
 * 逐曲偏移的稳定键: 优先曲目 id(如 netease:123, 同步回来的曲目也会重建成同一 id), 兜底 playlistKey。
 * 必须与 Rust `lyric_offsets::track_key` 一致
 */
export function lyricUserOffsetStorageKey(
  track: (KeyedTrack & { playlistKey?: string | null }) | null | undefined,
): string {
  return trackPartId(track) || (track?.playlistKey ?? '').trim()
}

/** 分 P 的键对应的整个视频的键；旧版几个分 P 共用它 */
export function wholeVideoOffsetKey(key: string): string {
  return /^bilibili:[^:]+(?=:)/.exec(key)?.[0] ?? ''
}

/** 记着这首歌偏移的键。旧版记在整个视频名下的，没有别的分 P 的记录时才算这一集的 */
export function recordedLyricOffsetKey(offsets: Readonly<Record<string, number>>, key: string): string | undefined {
  if (key in offsets) return key
  const video = wholeVideoOffsetKey(key)
  return video && video in offsets && !hasOtherParts(offsets, key) ? video : undefined
}

export function hasOtherParts(offsets: Readonly<Record<string, number>>, key: string): boolean {
  const parts = `${wholeVideoOffsetKey(key)}:`
  return Object.keys(offsets).some(other => other !== key && other.startsWith(parts))
}
