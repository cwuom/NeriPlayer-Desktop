// 「不喜欢」名单对一首歌的判定（对齐 Android DislikeRuleIndex 与 DislikeScreening）
import type { NeteaseArtistLink } from '@/modules/library/artistNavigation'
import { heartbeatKey, heartbeatSongId } from '@/modules/playback/heartbeat'
import type { TrackInfo } from '@/types/track'
import { ARTIST_ID_PREFIX, dislikeArtistKey, dislikeArtistKeys, isBlockingAt, originalArtist, type DislikeEntry } from './dislikedArtists'

/** 一首歌会被名单里的哪些 key 拦下 */
export interface SongDislikeKeys {
  song: string
  artists: ReadonlySet<string>
  /** 没有歌手编号的网易云歌曲，用这些名字键去对按编号记的条目 */
  unnumbered: ReadonlySet<string>
}

export function songDislikeKeys(
  track: Pick<TrackInfo, 'id' | 'artist' | 'syncPayload'>, artists: readonly NeteaseArtistLink[] = [], nameOnly: readonly string[] = [],
): SongDislikeKeys {
  const artist = originalArtist(track)
  // 几位歌手之间是带空格的斜杠，AC/DC 这样的名字不拆开，免得对上名叫 DC 的另一位
  // 歌单和歌手页用逗号隔开，可“Tyler, The Creator”是一位，所以整个名字也要对一遍
  const names = artists.length || heartbeatSongId(track) === null ? []
    : artist.split(' / ').flatMap(name => [name, ...name.split(', ')]).filter(name => name.trim())
  return {
    song: heartbeatKey(track),
    artists: dislikeArtistKeys(artist, artists, nameOnly),
    unnumbered: new Set(names.map(name => dislikeArtistKey(0, name))),
  }
}

/** 歌曲和歌手的 key 可能一样，要连类型一起认 */
export function entryKey({ kind, key }: Pick<DislikeEntry, 'kind' | 'key'>): string {
  return `${kind}|${key}`
}

type RankedEntry = [rank: number, entry: DislikeEntry]

function indexBy(entries: readonly RankedEntry[], keyOf: (entry: DislikeEntry) => string | null): Map<string, RankedEntry[]> {
  const index = new Map<string, RankedEntry[]>()
  for (const ranked of entries) {
    const key = keyOf(ranked[1])
    if (key !== null) index.set(key, [...index.get(key) ?? [], ranked])
  }
  return index
}

/** 按编号记的歌手另有一个名字键，用标记时的名字算出 */
function numberedArtistNameKey({ kind, key, title }: DislikeEntry): string | null {
  return kind === 'ARTIST' && key.startsWith(ARTIST_ID_PREFIX) && title?.trim() ? dislikeArtistKey(0, title) : null
}

/** 名单可以有上千条，队列也可以有上万首，逐条比对会卡住界面，所以先按 key 建好索引 */
export class DislikeRules {
  private readonly songs: Map<string, RankedEntry[]>
  private readonly artists: Map<string, RankedEntry[]>
  private readonly numberedArtists: Map<string, RankedEntry[]>
  private readonly deadlines: number[]
  readonly isEmpty: boolean

  constructor(private readonly entries: readonly DislikeEntry[]) {
    // 永久条目优先：同时命中时不消耗计次条目的次数
    const ranked = [...entries]
      .sort((left, right) => Number(right.permanent) - Number(left.permanent))
      .map((entry, rank): RankedEntry => [rank, entry])
    this.songs = indexBy(ranked, entry => entry.kind === 'SONG' ? entry.key : null)
    this.artists = indexBy(ranked, entry => entry.kind === 'ARTIST' ? entry.key : null)
    this.numberedArtists = indexBy(ranked, numberedArtistNameKey)
    this.deadlines = entries.flatMap(entry => entry.blockUntilMs ?? [])
    this.isEmpty = entries.length === 0
  }

  /** 说的是这首歌或者它某位歌手的条目，不管还生不生效 */
  matching(keys: SongDislikeKeys): DislikeEntry[] {
    const found = [...this.songs.get(keys.song) ?? []]
    if (this.artists.size > 0) for (const key of keys.artists) found.push(...this.artists.get(key) ?? [])
    if (this.numberedArtists.size > 0) for (const key of keys.unnumbered) found.push(...this.numberedArtists.get(key) ?? [])
    return found.sort(([left], [right]) => left - right).map(([, entry]) => entry)
  }

  /** 正拦着这首歌的那一条 */
  blocking(keys: SongDislikeKeys, nowMs: number): DislikeEntry | undefined {
    return this.matching(keys).find(entry => isBlockingAt(entry, nowMs))
  }

  /** 这一刻正拦着歌的条目 */
  blockedKeys(nowMs: number): ReadonlySet<string> {
    return new Set(this.entries.filter(entry => isBlockingAt(entry, nowMs)).map(entryKey))
  }

  /** 之后最早有条目按天数到期的时刻，在那之前判定都不会变；没有就是 null */
  nextDeadline(nowMs: number): number | null {
    let next: number | null = null
    for (const deadline of this.deadlines) if (deadline > nowMs && (next === null || deadline < next)) next = deadline
    return next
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
