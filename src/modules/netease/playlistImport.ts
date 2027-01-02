// 网易云歌单里每首歌的加入时间，以及把整张歌单放进本地歌单时怎么沿用它
import type { TrackInfo } from '@/types/track'
import { asArray, dig } from '@/utils/json'

/** 曲目 id → 加入网易云歌单的时间（毫秒） */
export type NeteaseAddedTimes = Record<string, number>

/** 歌单详情里 trackIds 是全量的，tracks 里没有加入时间 */
export function neteaseAddedTimes(playlist: unknown): NeteaseAddedTimes {
  const times: NeteaseAddedTimes = {}
  for (const entry of asArray(dig(playlist, 'trackIds'))) {
    const at = Number(dig(entry, 'at'))
    if (Number.isSafeInteger(at) && at > 0) times[`netease:${String(dig(entry, 'id'))}`] = at
  }
  return times
}

/**
 * 选中了整张歌单时，返回带上加入时间的曲目，按 `all` 的顺序，不跟随页面上临时选的排序。
 * 只挑了几首是用户现在想加的，仍算刚加入，不能按别人当年加入的时间埋到歌单中间，这时返回 null。
 * 时间不写进页面上的曲目：收藏的歌单快照会比较它，写进去会让每张收藏都重新上传一遍
 */
export function wholePlaylistWithTimes(
  selected: readonly TrackInfo[],
  all: readonly TrackInfo[],
  times: NeteaseAddedTimes,
): TrackInfo[] | null {
  if (selected.length === 0 || selected.length !== all.length) return null
  if (!selected.some(track => times[track.id])) return null
  return all.map(track => ({ ...track, addedAt: times[track.id] ?? 0 }))
}
