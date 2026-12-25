// 模组排过的队列怎么并回去
import type { TrackInfo } from '@/types/track'

export const placeOf = (songs: readonly TrackInfo[], { id }: Pick<TrackInfo, 'id'>): number => songs.findIndex(song => song.id === id)

/** 模组自己音源的歌交回来以后是重新认出来的，队列里本来就有的还用原来那一份 */
export function keepingOwn(own: readonly TrackInfo[], arranged: readonly TrackInfo[]): TrackInfo[] {
  const known = new Set(own)
  const byId = new Map(own.map(song => [song.id, song]))
  return arranged.map(song => (known.has(song) ? song : byId.get(song.id) ?? song))
}

/** 队列里已经有的不再加，同一首也只加一次 */
export function newSongs(queue: readonly TrackInfo[], more: readonly TrackInfo[]): TrackInfo[] {
  const known = new Set(queue.map(({ id }) => id))
  return more.filter(({ id }) => !known.has(id) && !!known.add(id))
}
