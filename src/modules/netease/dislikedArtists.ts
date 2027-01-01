// 「不喜欢这位歌手」的歌手 key 与屏蔽判定。名单和 Android 共用同步归档里的同一份，
// key 的写法必须与 Android SongItem.dislikeArtistKeys 逐字一致，否则两端互相认不出对方的标记
import type { NeteaseArtistLink } from '@/modules/library/artistNavigation'
import type { TrackInfo } from '@/types/track'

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

/** 按网易云歌手编号记的条目，key 以它开头 */
export const ARTIST_ID_PREFIX = 'netease-artist:'

export function dislikeArtistKey(id: number, name: string): string {
  return id > 0 ? `${ARTIST_ID_PREFIX}${id}` : `artist:${name.trim().toLowerCase()}`
}

/** 歌手名改过的歌按改之前的名字建键，另一台设备上的同一首歌才认得出来 */
export function originalArtist(track: Pick<TrackInfo, 'artist' | 'syncPayload'>): string {
  const original = track.syncPayload?.originalArtist ?? track.syncPayload?.original_artist
  return typeof original === 'string' && original.trim() ? original : track.artist
}

/** 旧版 Android 按整串歌手名建的键：完整歌手列表排序后拼接，没有列表时用展示的歌手名 */
export function artistIdentityKey(artist: string, artists: readonly NeteaseArtistLink[]): string {
  const joined = artists.map(item => item.name.trim()).filter(Boolean).sort().join('/')
  return (joined || artist.trim()).toLowerCase()
}

function splitArtists(artist: string): string[] {
  return artist.split('/').map(name => name.trim()).filter(Boolean)
}

/** 旧版桌面端的网易云歌单、专辑和歌手页用逗号连接歌手名，没有 id 的合唱会整串记成一位歌手 */
function commaJoinedKey(names: readonly string[]): string[] {
  return names.length > 1 ? [dislikeArtistKey(0, names.join(', '))] : []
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
    const names = splitArtists(artist)
    for (const key of [...names.map(name => dislikeArtistKey(0, name)), ...commaJoinedKey(names)]) keys.add(key)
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
  const joinedKeys = [artistIdentityKey(artist, artists), ...(artists.length ? [] : commaJoinedKey(splitArtists(artist)))]
  const choices = new Map<string, DislikeArtistChoice>()
  for (const { id, name } of links) {
    const key = dislikeArtistKey(id, name)
    if (choices.has(key)) continue
    const keys = new Set([key, dislikeArtistKey(0, name), ...joinedKeys].filter(Boolean))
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

/** 屏蔽次数用完了 */
export function countExhausted(entry: DislikeEntry): boolean {
  return entry.suppressCount !== null && entry.suppressUsed >= entry.suppressCount
}

/** 次数和天数都设了时，任意一项到期就恢复推荐；三项都没有的旧条目一直屏蔽 */
export function isBlockingAt(entry: DislikeEntry, nowMs: number): boolean {
  return entry.permanent || (!countExhausted(entry) && (entry.blockUntilMs === null || nowMs < entry.blockUntilMs))
}
