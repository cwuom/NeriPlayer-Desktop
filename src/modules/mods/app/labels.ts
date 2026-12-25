// 模组改过歌名、歌手和封面的歌。改动只用来显示，存进歌单、历史和同步的仍是原来的
import type { TrackInfo } from '@/types/track'

export type Labels = Pick<TrackInfo, 'title' | 'artist' | 'coverUrl'>

const MAX_LABELS = 5_000
const known = new Map<string, { original: Labels, shown: Labels }>()

export const labelsOf = ({ title, artist, coverUrl }: Labels): Labels => ({ title, artist, coverUrl })

export const sameLabels = (left: Labels, right: Labels): boolean =>
  left.title === right.title && left.artist === right.artist && left.coverUrl === right.coverUrl

/** 改字以前的样子。没有模组改过时原样返回，不花时间 */
export function originalOf<T extends TrackInfo>(track: T): T {
  const entry = known.size ? known.get(track.id) : undefined
  return entry && sameLabels(entry.shown, track) ? { ...track, ...entry.original } : track
}

/** 没有模组改过时就是传进来的那个数组 */
export const originalsOf = <T extends TrackInfo>(tracks: readonly T[]): readonly T[] => (known.size ? tracks.map(originalOf) : tracks)

/** 换上 `labels`，记着原来的。`track` 可能是已经改过一次的 */
export function relabeled<T extends TrackInfo>(track: T, labels: Partial<Labels>): T {
  const original = labelsOf(originalOf(track))
  const shown = { ...labelsOf(track), ...labels }
  known.delete(track.id)
  if (sameLabels(original, shown)) return sameLabels(track, shown) ? track : { ...track, ...shown }
  known.set(track.id, { original, shown })
  if (known.size > MAX_LABELS) known.delete(known.keys().next().value as string)
  return sameLabels(track, shown) ? track : { ...track, ...shown }
}
