export type LocalTrackSortBy = 'default' | 'added' | 'modified' | 'title' | 'artist' | 'album' | 'duration'

interface SortableTrack {
  title: string
  artist: string
  album: string
  durationMs: number
  addedAt?: number
  fileModifiedMs?: number
}

const textOrder = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' })

/** 两边都有值时返回 null；缺的一方不管升序降序都排在最后 */
function missingLast(leftKnown: boolean, rightKnown: boolean): number | null {
  return leftKnown && rightKnown ? null : Number(rightKnown) - Number(leftKnown)
}

export function isKnownTime(time: number | undefined): time is number {
  return typeof time === 'number' && Number.isFinite(time) && time > 0
}

function compareTimes(left = 0, right = 0, sign: 1 | -1): number {
  return missingLast(isKnownTime(left), isKnownTime(right)) ?? sign * (left - right)
}

function compareText(left: string, right: string, sign: 1 | -1): number {
  return missingLast(left.trim() !== '', right.trim() !== '') ?? sign * textOrder.compare(left, right)
}

export function sortLocalTracks<T extends SortableTrack>(
  tracks: readonly T[], sortBy: LocalTrackSortBy, descending = false,
): T[] {
  const result = [...tracks]
  const sign = descending ? -1 : 1
  switch (sortBy) {
    case 'default': return descending ? result.reverse() : result
    case 'added': return result.sort((left, right) => compareTimes(left.addedAt, right.addedAt, sign))
    case 'modified': return result.sort((left, right) => compareTimes(left.fileModifiedMs, right.fileModifiedMs, sign))
    case 'duration': return result.sort((left, right) => sign * (left.durationMs - right.durationMs))
    default: return result.sort((left, right) => compareText(left[sortBy], right[sortBy], sign))
  }
}
