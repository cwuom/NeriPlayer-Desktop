// 「不喜欢」名单对一首歌的判定（对齐 Android DislikeRuleIndex 与 DislikeScreening）
import type { NeteaseArtistLink } from '@/modules/library/artistNavigation'
import { heartbeatKey } from '@/modules/playback/heartbeat'
import type { TrackInfo } from '@/types/track'
import { dislikeArtistKeys, isBlockingAt, type DislikeEntry } from './dislikedArtists'

/** 一首歌会被名单里的哪些 key 拦下 */
export interface SongDislikeKeys {
  song: string
  artists: ReadonlySet<string>
}

export function songDislikeKeys(
  track: Pick<TrackInfo, 'id' | 'artist'>, artists: readonly NeteaseArtistLink[], nameOnly: readonly string[] = [],
): SongDislikeKeys {
  return { song: heartbeatKey(track), artists: dislikeArtistKeys(track.artist, artists, nameOnly) }
}

type RankedEntry = [rank: number, entry: DislikeEntry]

function indexByKey(entries: readonly RankedEntry[], kind: DislikeEntry['kind']): Map<string, RankedEntry[]> {
  const index = new Map<string, RankedEntry[]>()
  for (const ranked of entries) {
    const { key, kind: entryKind } = ranked[1]
    if (entryKind === kind) index.set(key, [...index.get(key) ?? [], ranked])
  }
  return index
}

/** 名单可以有上千条，队列也可以有上万首，逐条比对会卡住界面，所以先按 key 建好索引 */
export class DislikeRules {
  private readonly songs: Map<string, RankedEntry[]>
  private readonly artists: Map<string, RankedEntry[]>

  constructor(entries: readonly DislikeEntry[]) {
    // 永久条目优先：同时命中时不消耗计次条目的次数
    const ranked = [...entries]
      .sort((left, right) => Number(right.permanent) - Number(left.permanent))
      .map((entry, rank): RankedEntry => [rank, entry])
    this.songs = indexByKey(ranked, 'SONG')
    this.artists = indexByKey(ranked, 'ARTIST')
  }

  /** 说的是这首歌或者它某位歌手的条目，不管还生不生效 */
  matching(keys: SongDislikeKeys): DislikeEntry[] {
    const found = [...this.songs.get(keys.song) ?? []]
    if (this.artists.size > 0) for (const key of keys.artists) found.push(...this.artists.get(key) ?? [])
    return found.sort(([left], [right]) => left - right).map(([, entry]) => entry)
  }

  /** 正拦着这首歌的那一条 */
  blocking(keys: SongDislikeKeys, nowMs: number): DislikeEntry | undefined {
    return this.matching(keys).find(entry => isBlockingAt(entry, nowMs))
  }
}

export interface DislikeCandidate<T> {
  item: T
  keys: SongDislikeKeys
}

export interface DislikeFilterResult<T> {
  accepted: T[]
  /** 拦下过歌的计次条目：这批歌真正被采用后才记一次跳过 */
  rejected: DislikeEntry[]
  /** 次数已用完、还没提示过的条目和它这次放行的歌 */
  released: Map<T, DislikeEntry>
}

/** 按名单过滤一批歌，这里只判定不计次 */
export function filterDisliked<T>(
  candidates: readonly DislikeCandidate<T>[], rules: DislikeRules, nowMs: number,
): DislikeFilterResult<T> {
  const accepted: T[] = []
  const rejected = new Set<DislikeEntry>()
  const released = new Map<T, DislikeEntry>()
  for (const { item, keys } of candidates) {
    const matched = rules.matching(keys)
    const blocking = matched.find(entry => isBlockingAt(entry, nowMs))
    if (blocking) {
      if (!blocking.permanent && blocking.suppressCount !== null) rejected.add(blocking)
      continue
    }
    accepted.push(item)
    const release = matched.find(entry => entry.suppressCount !== null && entry.suppressUsed === entry.suppressCount)
    if (release) released.set(item, release)
  }
  return { accepted, rejected: [...rejected], released }
}
