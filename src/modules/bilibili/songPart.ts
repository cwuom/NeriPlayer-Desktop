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

/**
 * 选中的歌各自对应队列里的哪个位置，一个位置只给一首。
 * 没写是哪一 P 的能算作任何一 P，所以先配写明了同一 P 的，再给写明的认队列里没写的，没写的先配同样没写的，剩下的最后挑。
 * `playing` 是正在播放的位置，有几份一样的歌时先认它
 */
export function claimQueuedCopies(queue: readonly TrackInfo[], tracks: readonly TrackInfo[], playing = -1): Map<TrackInfo, number> {
  const places = new Map<string, number[]>()
  queue.forEach((item, index) => {
    const same = places.get(item.id) ?? []
    if (index === playing) same.unshift(index)
    else same.push(index)
    places.set(item.id, same)
  })
  const taken = new Set<number>()
  const claims = new Map<TrackInfo, number>()
  const claim = (matches: (one: TrackInfo, other: TrackInfo) => boolean) => {
    for (const track of tracks) {
      const place = claims.has(track) ? undefined
        : places.get(track.id)?.find(index => !taken.has(index) && matches(queue[index], track))
      if (place === undefined) continue
      taken.add(place)
      claims.set(track, place)
    }
  }
  const isNamed = (track: TrackInfo) => resolveBiliVideoSkipCid(track) !== null
  claim((one, other) => isNamed(other) && songPartKey(one) === songPartKey(other))
  claim((one, other) => isNamed(other) && isSameSong(one, other))
  claim((one, other) => songPartKey(one) === songPartKey(other))
  claim(isSameSong)
  return claims
}
