// 歌曲在应用与模组之间的格式。这是公开契约，和手机端一样：字段只增不改名。
// 本地路径、服务器地址和带凭据的链接不会交给模组
import { digest } from '@/modules/mods/digest'
import { trackInfoToLtTrack } from '@/stores/listenTogether/mapper'
import { LtChannels } from '@/stores/listenTogether/protocol'
import { displayAlbum } from '@/modules/library/albumDisplay'
import { modPicture } from '@/modules/mods/network'
import { clippedText, fieldsOf, isFields, listOf, numberOf, textOf, type Fields } from '@/modules/mods/read'
import { MOD_SOURCE, modMediaUriOf, modSongRefOf, modTrackId } from '@/modules/mods/songRef'
import type { InstalledMod } from '@/modules/mods/types'
import { isServerCover } from '@/utils/cover/serverCover'
import type { ModBadge, ModSongInfo, TrackInfo } from '@/types/track'

export interface ModSong {
  id: string
  /** 内置平台用平台名，模组歌曲用模组编号 */
  source: string
  partId?: string
  title: string
  artist: string
  artists?: { id: string, name: string }[]
  album: string
  albumId?: string
  durationMs: number
  coverUrl: string | null
}

const MAX_TEXT = 512
const MAX_ARTISTS = 20
const MAX_BADGES = 3
const MAX_BADGE_CHARS = 16
const MAX_REASON_CHARS = 200
const MAX_DURATION_MS = 7 * 24 * 60 * 60 * 1000
const MAX_KNOWN = 5_000

const PLATFORM_SOURCES: Record<string, string> = {
  [LtChannels.NETEASE]: 'netease',
  [LtChannels.BILIBILI]: 'bilibili',
  [LtChannels.YOUTUBE_MUSIC]: 'youtube',
  [LtChannels.QQ_MUSIC]: 'qq',
}

function identityOf(track: TrackInfo): Pick<ModSong, 'id' | 'source' | 'partId'> {
  const ref = modSongRefOf(track)
  if (ref) return { id: ref.songId, source: ref.modId }
  const { channelId, audioId, subAudioId } = trackInfoToLtTrack(track)
  const source = PLATFORM_SOURCES[channelId]
  if (!source) return { id: digest(track.id), source: channelId === LtChannels.SUBSONIC ? 'server' : 'local' }
  return { id: audioId, source, ...(source === 'bilibili' && subAudioId ? { partId: subAudioId } : {}) }
}

export const modSourceOf = (track: TrackInfo): string => identityOf(track).source

/** 不带服务器地址和本地路径的封面，其他的是 null */
export const publicCover = (url: string): string | null =>
  /^https?:\/\//.test(url) && !isServerCover(url) && !/^https?:\/\/asset\.localhost/.test(url) ? url.split('#')[0] : null

export function describeSong(track: TrackInfo): ModSong {
  const { artists, albumId } = track.modInfo ?? {}
  return {
    ...identityOf(track),
    title: track.title,
    artist: track.artist,
    album: displayAlbum(track.album),
    ...(artists?.length ? { artists: artists.map(({ id, name }) => ({ id, name })) } : {}),
    ...(albumId ? { albumId } : {}),
    durationMs: track.durationMs,
    coverUrl: publicCover(track.coverUrl),
  }
}

const nameOf = (value: unknown): string => (isFields(value) ? textOf(value.name) : textOf(value)) ?? ''
const namesOf = (value: unknown): string =>
  Array.isArray(value) ? value.map(nameOf).filter(name => name.trim()).join(' / ') : nameOf(value)

/** `artist` 是显示的文字，没写时用 `artists` 里的名字 */
export const artistTextOf = (song: Fields): string =>
  (namesOf(song.artist).trim() ? namesOf(song.artist) : namesOf(song.artists)).slice(0, MAX_TEXT)

function linkId(value: unknown): string | null {
  const id = textOf(value)
  return id && id.length <= MAX_TEXT ? id : null
}

/** 有编号的才能打开歌手页 */
export function artistLinksOf(song: Fields): { id: string, name: string }[] {
  const links = new Map<string, string>()
  for (const value of [song.artists, song.artist].flatMap(item => (Array.isArray(item) ? item : [item]))) {
    const { id: rawId, name: rawName } = fieldsOf(value)
    const [id, name] = [linkId(rawId), textOf(rawName)?.slice(0, MAX_TEXT)]
    if (id && name?.trim() && !links.has(id)) links.set(id, name)
  }
  return [...links].slice(0, MAX_ARTISTS).map(([id, name]) => ({ id, name }))
}

/** 小标签，文字全由模组定，应用只管放得下 */
export function badgesOf(value: Fields): ModBadge[] {
  const badges = new Map<string, ModBadge>()
  for (const badge of listOf(value.badges)) {
    const text = textOf(isFields(badge) ? badge.text : badge)?.trim().slice(0, MAX_BADGE_CHARS)
    const tone = isFields(badge) ? textOf(badge.tone)?.slice(0, 32) : undefined
    if (text) badges.set(`${text}|${tone ?? ''}`, { text, ...(tone ? { tone } : {}) })
  }
  return [...badges.values()].slice(0, MAX_BADGES)
}

export function durationOf(value: Fields): number {
  const duration = numberOf(value.durationMs) ?? 0
  return duration >= 0 && duration <= MAX_DURATION_MS ? Math.trunc(duration) : 0
}

const albumTitleOf = (song: Fields): string =>
  clippedText(isFields(song.album) ? song.album.title : song.album, MAX_TEXT)

function infoOf(song: Fields): ModSongInfo | undefined {
  const artists = artistLinksOf(song)
  const albumId = linkId(isFields(song.album) ? song.album.id : song.albumId)
  const badges = badgesOf(song)
  const disabled = typeof song.disabled === 'string' && song.disabled.trim() ? song.disabled.slice(0, MAX_REASON_CHARS) : ''
  const info: ModSongInfo = {
    ...(artists.length ? { artists } : {}),
    ...(albumId ? { albumId } : {}),
    ...(badges.length ? { badges } : {}),
    ...(disabled ? { disabled } : {}),
  }
  return Object.keys(info).length ? info : undefined
}

/** 模组返回的一首歌；缺少编号或标题时是 null */
export function readModSong(mod: InstalledMod, value: unknown): TrackInfo | null {
  const song = fieldsOf(value)
  const id = modTrackId(mod.manifest.id, textOf(song.id) ?? '')
  const title = clippedText(song.title, MAX_TEXT)
  if (!id || !title.trim()) return null
  const mediaUri = modMediaUriOf({ id })
  const modInfo = infoOf(song)
  return {
    id,
    title,
    artist: artistTextOf(song),
    album: albumTitleOf(song),
    durationMs: durationOf(song),
    coverUrl: modPicture(mod, song.coverUrl),
    audioUrl: '',
    source: MOD_SOURCE,
    syncPayload: { channelId: MOD_SOURCE, audioId: id.slice(MOD_SOURCE.length + 1), mediaUri },
    ...(modInfo ? { modInfo } : {}),
  }
}

export const readModSongs = (mod: InstalledMod, values: unknown): TrackInfo[] =>
  listOf(values).map(value => readModSong(mod, value)).filter((song): song is TrackInfo => !!song)

/** 平台自己的图片服务器收不到任何对模组有用的信息，不必写进联网名单 */
const PLATFORMS: Record<string, { id: RegExp, covers: RegExp }> = {
  netease: { id: /^\d{1,18}$/, covers: /^[a-z0-9-]+\.music\.126\.net$/ },
  bilibili: { id: /^(\d{1,18}|BV[0-9A-Za-z]{10})$/, covers: /^[a-z0-9-]+\.hdslb\.com$/ },
  youtube: { id: /^[A-Za-z0-9_-]{6,20}$/, covers: /^([a-z0-9-]+\.ytimg\.com|(lh|yt)\d+\.(googleusercontent|ggpht)\.com)$/ },
}

function platformCover(value: unknown, platforms = Object.values(PLATFORMS)): string {
  try {
    const url = new URL(textOf(value) ?? '')
    const plain = !url.port && !url.username && !url.password && /^https?:$/.test(url.protocol)
    return plain && platforms.some(platform => platform.covers.test(url.hostname)) ? url.href : ''
  } catch {
    return ''
  }
}

/** 给应用里已有的歌换封面，内置平台的图片和自己联网名单里的地址都可以 */
export const usableCover = (mod: InstalledMod, url: unknown): string => platformCover(url) || modPicture(mod, url)

/** 多个分集的视频，哪一集写在专辑里 */
function biliPart(song: Fields): string {
  const part = textOf(song.partId) ?? ''
  return /^\d{1,18}$/.test(part) ? part : ''
}

const platformAlbum = (source: string, part: string, song: Fields): string =>
  (source === 'bilibili' ? ['Bilibili', part].filter(Boolean).join('|') : albumTitleOf(song))

/** 内置平台的歌只要编号就能重新得到，自己存过编号的模组下次启动还能用。其他来源认不出来 */
function platformSong(mod: InstalledMod, song: Fields): TrackInfo | null {
  const source = textOf(song.source) ?? ''
  const platform = PLATFORMS[source]
  const id = textOf(song.id) ?? ''
  const title = clippedText(song.title, MAX_TEXT)
  if (!platform?.id.test(id) || !title.trim()) return null
  const part = source === 'bilibili' ? biliPart(song) : ''
  return {
    id: [source, id, part].filter(Boolean).join(':'),
    title,
    artist: artistTextOf(song),
    album: platformAlbum(source, part, song),
    durationMs: durationOf(song),
    coverUrl: platformCover(song.coverUrl, [platform]) || modPicture(mod, song.coverUrl),
    audioUrl: '',
    source,
  }
}

const keyOf = (song: Fields | ModSong): string => {
  const { source, id, partId } = song as Fields
  return `${textOf(source)}|${textOf(id)}|${textOf(partId) ?? ''}`
}

const isBiliSong = ({ id }: TrackInfo): boolean => id.startsWith('bilibili:')

/**
 * 歌单里的一首是哪一首。多集视频的编号在歌单里带着是哪一集，从播放历史放起的不带，
 * 直接比编号会对不上，或者对到整个视频上，要照模组看到的来认
 */
export const listedKeyOf = (track: TrackInfo): string => (isBiliSong(track) ? keyOf(identityOf(track)) : track.id)

/**
 * 模组交来的 `value` 指的是歌单里的哪一首，和 `listedKeyOf` 对得上。
 * 哪一集要看它写的：整个视频放过以后，播放器会把查出来的那一集记在 `track` 上
 */
export const wantedKeyOf = (value: unknown, track: TrackInfo): string => (isBiliSong(track) ? keyOf(fieldsOf(value)) : track.id)

/**
 * 把模组交回来的歌对应到应用里真正的那一首
 *
 * 本地和服务器歌曲给模组的只是摘要，不能从内容还原，所以记住最近交出去过的歌。
 * 模组只能用应用给过它的歌、内置平台的歌和自己音源的歌，编不出一个本地路径来
 */
const known = new Map<string, TrackInfo>()
/** 按脚本给的内容还原出来的歌。歌名是脚本写的，不能顶替应用自己知道的那一首 */
const scripted = new WeakSet<TrackInfo>()

/** 交给模组的歌都要经过这里 */
export function shareSong(track: TrackInfo): ModSong {
  const song = describeSong(track)
  if (scripted.has(track)) return song
  const key = keyOf(song)
  known.delete(key)
  known.set(key, track)
  if (known.size > MAX_KNOWN) known.delete(known.keys().next().value as string)
  return song
}

export const shareSongs = (tracks: readonly TrackInfo[]): ModSong[] => tracks.map(shareSong)

const isOwn = (mod: InstalledMod, song: Fields): boolean => song.source == null || textOf(song.source) === mod.manifest.id

function rebuilt(mod: InstalledMod, song: Fields): TrackInfo | null {
  const track = platformSong(mod, song)
  if (track) scripted.add(track)
  return track
}

/**
 * `fallback` 是还要再找一遍的歌，例如播放队列和歌单，只在前面都没找到时才会读。
 * 结果和 `values` 一一对应，认不出来的是 null
 */
export async function findSongs(
  mod: InstalledMod, values: readonly unknown[], fallback: () => readonly TrackInfo[] | Promise<readonly TrackInfo[]> = () => [],
): Promise<(TrackInfo | null)[]> {
  const songs = values.map(fieldsOf)
  // 自己音源的歌以这次给的内容为准，没写来源的也算自己的
  const found = songs.map(song => (isOwn(mod, song) ? readModSong(mod, song) : known.get(keyOf(song)) ?? rebuilt(mod, song)))
  if (found.every(Boolean)) return found
  const others = new Map<string, TrackInfo>()
  for (const track of await fallback()) {
    const key = keyOf(describeSong(track))
    if (!others.has(key)) others.set(key, track)
  }
  return found.map((track, index) => track ?? others.get(keyOf(songs[index])) ?? null)
}

/**
 * 页面里的一首歌。只认模组自己拿得出全部内容的：只凭编号就给，等于告诉它别的模组看到了什么。
 * 内容对不上的内置平台歌曲照它写的还原
 */
export function givenSong(mod: InstalledMod, value: unknown): TrackInfo | null {
  const song = fieldsOf(value)
  if (isOwn(mod, song)) return readModSong(mod, song)
  const track = known.get(keyOf(song))
  const same = track && Object.entries(describeSong(track)).every(([name, content]) =>
    JSON.stringify(song[name] ?? null) === JSON.stringify(content ?? null))
  return same ? track : rebuilt(mod, song)
}
