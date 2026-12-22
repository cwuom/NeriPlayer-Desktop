// 心动模式「不喜欢这位歌手」的歌手 key 与屏蔽判定。名单和 Android 共用同步归档里的同一份，
// key 的写法必须与 Android SongItem.dislikeArtistKeys 逐字一致，否则两端互相认不出对方的标记
import type { NeteaseArtistLink } from '@/modules/library/artistNavigation'

/** 与后端 sync/merge/dislikes.rs 的 DislikeEntry 同构 */
export interface DislikeEntry {
  key: string
  kind: 'SONG' | 'ARTIST'
  permanent: boolean
  suppressCount: number | null
  suppressUsed: number
  blockUntilMs: number | null
  createdAtMs: number
  updatedAtMs: number
  title: string | null
  subtitle: string | null
}

export function dislikeArtistKey(id: number, name: string): string {
  return id > 0 ? `netease-artist:${id}` : `artist:${name.trim().toLowerCase()}`
}

/** 旧版 Android 按整串歌手名建的键：完整歌手列表排序后拼接，没有列表时用展示的歌手名 */
export function artistIdentityKey(artist: string, artists: readonly NeteaseArtistLink[]): string {
  const joined = artists.map(item => item.name.trim()).filter(Boolean).sort().join('/')
  return (joined || artist.trim()).toLowerCase()
}

function splitArtists(artist: string): string[] {
  return artist.split('/').map(name => name.trim()).filter(Boolean)
}

/**
 * 一首歌会被哪些歌手 key 拦下；没有歌手 id 时按名字拆开。
 *
 * nameOnly 是合唱里没有 id 的歌手，只加名字 key。他们不能并进 artists：Android 解析时会丢掉这些人，
 * 旧版整串 key 里没有他们的名字，并进去就认不出同步过来的旧标记
 */
export function dislikeArtistKeys(
  artist: string, artists: readonly NeteaseArtistLink[], nameOnly: readonly string[] = [],
): Set<string> {
  const keys = new Set<string>()
  if (artists.length === 0) {
    for (const name of splitArtists(artist)) keys.add(dislikeArtistKey(0, name))
  }
  for (const { id, name } of artists) {
    if (id > 0) keys.add(dislikeArtistKey(id, name))
    if (name.trim()) keys.add(dislikeArtistKey(0, name))
  }
  for (const name of nameOnly) keys.add(dislikeArtistKey(0, name))
  return keys.add(artistIdentityKey(artist, artists))
}

/**
 * 一首歌里可以单独屏蔽的一位歌手。第一个 key 是新标记写入的，其余是没有 id 的歌曲或
 * 旧版本可能写过的，命中任何一个都算已标记
 */
export interface DislikeArtistChoice {
  name: string
  keys: string[]
}

export function dislikeArtistChoices(
  artist: string, artists: readonly NeteaseArtistLink[], nameOnly: readonly string[] = [],
): DislikeArtistChoice[] {
  const named = artists.filter(item => item.name.trim())
  const links = named.length ? named : splitArtists(artist).map(name => ({ id: 0, name }))
  const joinedKey = artistIdentityKey(artist, artists)
  const choices = new Map<string, DislikeArtistChoice>()
  for (const { id, name } of links) {
    const key = dislikeArtistKey(id, name)
    if (choices.has(key)) continue
    const keys = new Set([key, dislikeArtistKey(0, name), joinedKey].filter(Boolean))
    choices.set(key, { name: name.trim(), keys: [...keys] })
  }
  const covered = new Set([...choices.values()].flatMap(choice => choice.keys))
  for (const name of nameOnly) {
    const key = dislikeArtistKey(0, name)
    if (covered.has(key)) continue
    covered.add(key)
    choices.set(key, { name: name.trim(), keys: [key] })
  }
  return [...choices.values()]
}

function countExhausted(entry: DislikeEntry): boolean {
  return entry.suppressCount !== null && entry.suppressUsed >= entry.suppressCount
}

/** 次数和天数都设了时，任意一项到期就恢复推荐；三项都没有的旧条目一直屏蔽 */
export function isBlockingAt(entry: DislikeEntry, nowMs: number): boolean {
  return entry.permanent || (!countExhausted(entry) && (entry.blockUntilMs === null || nowMs < entry.blockUntilMs))
}

export interface ArtistCandidate<T> {
  item: T
  artistKeys: ReadonlySet<string>
}

export interface ArtistFilterResult<T> {
  accepted: T[]
  /** 拦下过歌的计次条目：这批推荐真正被采用后才记一次跳过 */
  rejected: DislikeEntry[]
  /** 次数已用完、还没提示过的条目和它这次放行的歌 */
  released: Map<T, DislikeEntry>
}

/** 按歌手名单过滤一批推荐（对齐 Android OfficialHeartbeatSource.considerCandidate），这里只判定不计次 */
export function filterDislikedArtists<T>(
  candidates: readonly ArtistCandidate<T>[],
  entries: readonly DislikeEntry[],
  nowMs: number,
): ArtistFilterResult<T> {
  // 永久条目优先：同时命中时不消耗计次条目的次数
  const rules = [...entries].sort((left, right) => Number(right.permanent) - Number(left.permanent))
  const accepted: T[] = []
  const rejected = new Set<DislikeEntry>()
  const released = new Map<T, DislikeEntry>()
  for (const { item, artistKeys } of candidates) {
    const matched = rules.filter(entry => artistKeys.has(entry.key))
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
