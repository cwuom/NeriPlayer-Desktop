import type { TrackInfo } from '@/types/track'
import { COVER_SIZE_LIST, withCoverSize } from '@/utils/trackCover'

/** 首页每个分区最多显示的条目，与「更多」打开的完整列表一样都对齐 Android */
export const HOME_SECTION_LIMIT = 30
export const HOME_FULL_LIST_LIMIT = 100

/** 顺序对齐 Android HomeSectionOrder 的默认顺序；私人漫游不是一份歌单，由首页卡片单独呈现 */
export const NETEASE_HOME_SECTIONS = [
  { key: 'daily_recommend', titleKey: 'home.daily_recommend', kind: 'songs', requiresLogin: true, icon: 'today' },
  { key: 'personal_radar', titleKey: 'home.radar', kind: 'songs', requiresLogin: false, icon: 'radar' },
  { key: 'radar_playlists', titleKey: 'home.radar_playlists', kind: 'radar', requiresLogin: false, icon: 'explore' },
  { key: 'top_soaring', titleKey: 'home.trending', kind: 'songs', requiresLogin: false, icon: 'bolt' },
  { key: 'personalized_new_songs', titleKey: 'home.new_songs', kind: 'songs', requiresLogin: false, icon: 'new_releases' },
  { key: 'top_hot', titleKey: 'home.hot_rank', kind: 'songs', requiresLogin: false, icon: 'local_fire_department' },
  { key: 'top_new', titleKey: 'home.new_rank', kind: 'songs', requiresLogin: false, icon: 'trending_up' },
  { key: 'personalized', titleKey: 'home.for_you', kind: 'playlists', requiresLogin: false, icon: 'favorite' },
  { key: 'daily_resource', titleKey: 'home.daily_playlists', kind: 'playlists', requiresLogin: true, icon: 'event_note' },
  { key: 'high_quality', titleKey: 'home.high_quality_playlists', kind: 'playlists', requiresLogin: false, icon: 'workspace_premium' },
  { key: 'hot_playlists', titleKey: 'home.hot_playlists', kind: 'playlists', requiresLogin: false, icon: 'whatshot' },
  { key: 'acg_playlists', titleKey: 'home.acg_playlists', kind: 'playlists', requiresLogin: false, icon: 'animation' },
] as const

export type NeteaseHomeSource = typeof NETEASE_HOME_SECTIONS[number]['key']
export type HomeSectionKind = typeof NETEASE_HOME_SECTIONS[number]['kind']

/** 榜单和私人雷达本身就是网易云歌单，「更多」直接进歌单详情 */
const SECTION_PLAYLIST_IDS: Partial<Record<NeteaseHomeSource, string>> = {
  personal_radar: '3136952023',
  top_soaring: '19723756',
  top_hot: '3778678',
  top_new: '3779629',
}

/** 「更多」打开的页面；雷达歌单首页已经全部列出，没有更多 */
export function homeSectionMoreRoute(source: NeteaseHomeSource) {
  const playlistId = SECTION_PLAYLIST_IDS[source]
  if (playlistId) return { name: 'netease-playlist', params: { id: playlistId } }
  if (source === 'radar_playlists') return null
  return { name: 'netease-home-list', params: { source } }
}

export interface HomePlaylist {
  id: string
  name: string
  coverUrl: string
  trackCount: number
  playCount: number
}

export interface HomeSectionState {
  songs: TrackInfo[]
  playlists: HomePlaylist[]
  loading: boolean
  error: string | null
  /** 失败不展示（对齐 Android hidden）：没有旧内容时整块连同标题都不渲染，有旧内容时只留内容；error 照常保留，记作已加载 */
  hidden?: boolean
}

export const BILI_SHELF_BLOCK = 'bili-favorites'
// B 站收藏架原本排在新歌榜后面
const BILI_SHELF_AFTER = NETEASE_HOME_SECTIONS.findIndex(section => section.key === 'top_new')

/**
 * 把 B 站收藏架插进首页的网易云分区块：块的 key 是分区 key，并排榜单用 + 连接。
 * 新歌榜被风控隐藏时跟在它前面最近一个还显示的块后，前面都不显示时排在最前，不会跟着榜单一起消失
 */
export function insertBiliShelf<T extends { key: string }>(blocks: readonly T[]): Array<T | { key: typeof BILI_SHELF_BLOCK; biliShelf: true }> {
  const order: readonly string[] = NETEASE_HOME_SECTIONS.map(section => section.key)
  const beforeShelf = (key: string) => {
    const position = order.indexOf(key)
    return position >= 0 && position <= BILI_SHELF_AFTER
  }
  let index = 0
  blocks.forEach((block, position) => {
    if (block.key.split('+').some(beforeShelf)) index = position + 1
  })
  return [...blocks.slice(0, index), { key: BILI_SHELF_BLOCK, biliShelf: true }, ...blocks.slice(index)]
}

/** 失败不展示、又没有旧内容可显示的分区连同标题一起不渲染 */
export function isHomeSectionHidden(section: HomeSectionState): boolean {
  return section.hidden === true && section.songs.length === 0 && section.playlists.length === 0
}

type JsonRecord = Record<string, unknown>

function record(value: unknown): JsonRecord | null {
  return value !== null && typeof value === 'object' && !Array.isArray(value) ? value as JsonRecord : null
}

function text(value: unknown): string {
  return typeof value === 'string' ? value.trim() : ''
}

function positiveId(value: unknown): string | null {
  if (typeof value === 'number') return Number.isSafeInteger(value) && value > 0 ? String(value) : null
  if (typeof value !== 'string' || !/^\d+$/.test(value.trim())) return null
  const id = BigInt(value.trim())
  return id > 0n ? id.toString() : null
}

function nonnegativeInteger(value: unknown, fallback = 0): number {
  if (value === null || value === undefined || value === '') return fallback
  const number = Number(value)
  return Number.isSafeInteger(number) && number >= 0 ? number : fallback
}

function coverUrl(value: string): string {
  // Home cards render at 120-180 CSS px, so request 300 instead of the original
  return withCoverSize(value.replace(/^http:\/\//i, 'https://'), COVER_SIZE_LIST)
}

function firstArray(values: unknown[]): unknown[] {
  return values.find(Array.isArray) as unknown[] | undefined ?? []
}

function artists(value: unknown): string[] {
  return Array.isArray(value) ? value.map(item => text(record(item)?.name)).filter(Boolean) : []
}

/** 网易云歌曲对象（song/detail、推荐、心动模式同构）→ 曲目 */
export function parseNeteaseSong(value: unknown): TrackInfo | null {
  const container = record(value)
  const song = record(container?.song) ?? container
  if (!song) return null
  const id = positiveId(song.id), title = text(song.name)
  if (!id || !title) return null
  const album = record(song.al) ?? record(song.album)
  const primaryArtists = artists(song.ar)
  return {
    id: `netease:${id}`, title,
    artist: (primaryArtists.length ? primaryArtists : artists(song.artists)).join(' / '),
    album: text(album?.name),
    durationMs: nonnegativeInteger(song.dt, nonnegativeInteger(song.duration)),
    coverUrl: coverUrl(text(album?.picUrl) || text(album?.picUrl_str)),
    audioUrl: '', source: 'netease',
  }
}

function parsePlaylist(value: unknown): HomePlaylist | null {
  const playlist = record(value)
  if (!playlist) return null
  const id = positiveId(playlist.id), name = text(playlist.name)
  if (!id || !name) return null
  return {
    id, name,
    coverUrl: coverUrl(text(playlist.picUrl) || text(playlist.coverImgUrl) || text(playlist.coverUrl)),
    trackCount: nonnegativeInteger(playlist.trackCount, nonnegativeInteger(playlist.songCount)),
    playCount: nonnegativeInteger(playlist.playCount, nonnegativeInteger(playlist.playcount)),
  }
}

function uniqueItems<T extends { id: string }>(raw: unknown[], parse: (value: unknown) => T | null, limit: number): T[] {
  const seen = new Set<string>(), items: T[] = []
  for (const value of raw) {
    const item = parse(value)
    if (!item || seen.has(item.id)) continue
    seen.add(item.id)
    items.push(item)
    if (items.length === limit) break
  }
  return items
}

export function normalizeHomeSection(
  raw: unknown,
  kind: HomeSectionKind,
  limit = HOME_SECTION_LIMIT,
): Pick<HomeSectionState, 'songs' | 'playlists'> {
  const root = record(typeof raw === 'string' ? JSON.parse(raw) as unknown : raw)
  if (!root || Number(root.code) !== 200) throw new Error(`api_code=${root?.code ?? -1}`)
  const data = record(root.data)
  if (kind === 'songs') {
    const songs = firstArray([data?.dailySongs, data?.songs, root.data, root.result, root.songs, record(root.playlist)?.tracks])
    return { songs: uniqueItems(songs, parseNeteaseSong, limit), playlists: [] }
  }
  const playlists = firstArray([root.result, root.recommend, root.playlists, data?.playlists, data?.list])
  return { songs: [], playlists: uniqueItems(playlists, parsePlaylist, limit) }
}
