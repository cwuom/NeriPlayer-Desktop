// 模组排过的队列怎么并回去
import type { TrackInfo } from '@/types/track'
import { isSameSong, SongIndex } from './sameSong'

export const placeOf = (songs: readonly TrackInfo[], wanted: TrackInfo): number => songs.findIndex(song => isSameSong(song, wanted))

/** 模组自己音源的歌交回来以后是重新认出来的，队列里本来就有的还用原来那一份 */
export function keepingOwn(own: readonly TrackInfo[], arranged: readonly TrackInfo[]): TrackInfo[] {
  const known = new Set(own)
  const index = new SongIndex(own)
  return arranged.map(song => (known.has(song) ? song : index.find(song) ?? song))
}

/** 队列里已经有的不再加，同一首也只加一次 */
export function newSongs(queue: readonly TrackInfo[], more: readonly TrackInfo[]): TrackInfo[] {
  const known = new SongIndex(queue)
  return more.filter((song) => {
    if (known.find(song)) return false
    known.add(song)
    return true
  })
}
