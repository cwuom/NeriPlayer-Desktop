// 模组改过歌名、歌手和封面的歌。改动只用来显示，存进歌单、历史和同步的仍是原来的
import type { TrackInfo } from '@/types/track'

export type Labels = Pick<TrackInfo, 'title' | 'artist' | 'coverUrl'>

/** 够放一个很长的歌单，外加正在播放的队列 */
const MAX_SONGS = 20_000
const MAX_LOOKS = 16
/** 同一首歌在列表里和正在播放处可能被改成了两个样子，都要认得出来 */
const known = new Map<string, { original: Labels, shown: Labels }[]>()

export const labelsOf = ({ title, artist, coverUrl }: Labels): Labels => ({ title, artist, coverUrl })

export const sameLabels = (left: Labels, right: Labels): boolean =>
  left.title === right.title && left.artist === right.artist && left.coverUrl === right.coverUrl

/** 改字以前的样子。没有模组改过时原样返回，不花时间 */
export function originalOf<T extends TrackInfo>(track: T): T {
  const look = known.size ? known.get(track.id)?.find(({ shown }) => sameLabels(shown, track)) : undefined
  return look ? { ...track, ...look.original } : track
}

/** 没有模组改过时就是传进来的那个数组 */
export const originalsOf = <T extends TrackInfo>(tracks: readonly T[]): readonly T[] => (known.size ? tracks.map(originalOf) : tracks)

function withoutLook(id: string, look: Labels) {
  return (known.get(id) ?? []).filter(({ shown }) => !sameLabels(shown, look))
}

function remember(id: string, original: Labels, shown: Labels): void {
  const looks = [...withoutLook(id, shown), { original, shown }].slice(-MAX_LOOKS)
  known.delete(id)
  known.set(id, looks)
  if (known.size > MAX_SONGS) known.delete(known.keys().next().value as string)
}

/** 用户自己把这首歌写成了现在的样子，哪怕和模组改的一样，也算原来的 */
export function keepAsWritten(track: TrackInfo): void {
  if (known.has(track.id)) known.set(track.id, withoutLook(track.id, track))
}

/** 换上 `labels`，记着原来的。`track` 可能是已经改过一次的，它以前的样子别处可能还在用，不能忘 */
export function relabeled<T extends TrackInfo>(track: T, labels: Partial<Labels>): T {
  const original = labelsOf(originalOf(track))
  const shown = { ...labelsOf(track), ...labels }
  if (!sameLabels(original, shown)) remember(track.id, original, shown)
  return sameLabels(track, shown) ? track : { ...track, ...shown }
}
