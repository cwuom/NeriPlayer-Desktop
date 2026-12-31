import { resolveBiliVideoSkipCid } from '@/modules/playback/biliVideoSkip'
import type { TrackInfo } from '@/types/track'

/** 是不是同一首。同步来的分 P 共用视频的 id，两边都知道是哪一 P 时不一样才算两首 */
export function isSameSong(one: TrackInfo, other: TrackInfo): boolean {
  if (one.id !== other.id) return false
  const parts = [resolveBiliVideoSkipCid(one), resolveBiliVideoSkipCid(other)]
  return parts[0] === parts[1] || parts.includes(null)
}

/** 用来去重、比对选中的歌，知道是哪一 P 的分开算 */
export const songPartKey = (track: TrackInfo): string => `${track.id}|${resolveBiliVideoSkipCid(track) ?? ''}`
