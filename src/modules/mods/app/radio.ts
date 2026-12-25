// 电台每次问模组要一批歌时的几个数，和手机端一样
import type { TrackInfo } from '@/types/track'

/** 告诉它刚放过的最多几首 */
export const RADIO_RECENT = 20
/** 一次最多收下几首 */
export const RADIO_BATCH = 100

/** 同一批里重复的只留第一首，电台靠编号认出自己放过什么 */
export function pickRadioSongs(songs: readonly TrackInfo[]): TrackInfo[] {
  const seen = new Set<string>()
  return songs.filter(({ id }) => !seen.has(id) && !!seen.add(id))
}
