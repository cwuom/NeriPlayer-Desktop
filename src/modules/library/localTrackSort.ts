export type LocalTrackSortBy = 'default' | 'added' | 'modified' | 'title' | 'artist' | 'album' | 'duration'
  | 'plays' | 'listened' | 'played'

interface SortableTrack {
  title: string
  artist: string
  album: string
  durationMs: number
  addedAt?: number
  fileModifiedMs?: number
  /** 播放次数、一共听了多久、最近一次播放的时间，没听过就不填 */
  plays?: number
  listened?: number
  played?: number
}

const textOrder = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' })

/** 两边都有值时返回 null；缺的一方不管升序降序都排在最后 */
function missingLast(leftKnown: boolean, rightKnown: boolean): number | null {
  return leftKnown && rightKnown ? null : Number(rightKnown) - Number(leftKnown)
}

/** 大于 0 的才算有值，时长和时间都是用 0 表示不知道 */
export function isKnownTime(time: number | undefined): time is number {
  return typeof time === 'number' && Number.isFinite(time) && time > 0
}

function compareTimes(left = 0, right = 0, sign: 1 | -1): number {
  return missingLast(isKnownTime(left), isKnownTime(right)) ?? sign * (left - right)
}

function compareText(left: string, right: string, sign: 1 | -1): number {
  return missingLast(left.trim() !== '', right.trim() !== '') ?? sign * textOrder.compare(left, right)
}

/** 没听过的按 0 算：从少到多排时在最前面，正好用来找冷门歌 */
function comparePlays(left = 0, right = 0, sign: 1 | -1): number {
  return sign * (left - right)
}

const ORDERS: Record<Exclude<LocalTrackSortBy, 'default'>, (left: SortableTrack, right: SortableTrack, sign: 1 | -1) => number> = {
  added: (left, right, sign) => compareTimes(left.addedAt, right.addedAt, sign),
  modified: (left, right, sign) => compareTimes(left.fileModifiedMs, right.fileModifiedMs, sign),
  duration: (left, right, sign) => compareTimes(left.durationMs, right.durationMs, sign),
  title: (left, right, sign) => compareText(left.title, right.title, sign),
  artist: (left, right, sign) => compareText(left.artist, right.artist, sign),
  album: (left, right, sign) => compareText(left.album, right.album, sign),
  plays: (left, right, sign) => comparePlays(left.plays, right.plays, sign),
  listened: (left, right, sign) => comparePlays(left.listened, right.listened, sign),
  played: (left, right, sign) => comparePlays(left.played, right.played, sign),
}

export function sortLocalTracks<T extends SortableTrack>(
  tracks: readonly T[], sortBy: LocalTrackSortBy, descending = false,
): T[] {
  const result = [...tracks]
  if (sortBy === 'default') return descending ? result.reverse() : result
  const compare = ORDERS[sortBy]
  return result.sort((left, right) => compare(left, right, descending ? -1 : 1))
}
