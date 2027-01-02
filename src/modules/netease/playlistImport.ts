// 网易云歌单里每首歌的加入时间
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
