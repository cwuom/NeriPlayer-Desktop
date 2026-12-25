// 模组音源里的歌单、专辑、歌手和分区，以及怎么把几页接起来
import type { ModBadge, TrackInfo } from '@/types/track'
import type { ModListKind } from '../types'

export const LIST_TYPES = ['songs', 'albums', 'artists', 'playlists'] as const
export type ModListType = typeof LIST_TYPES[number]

export const listTypeOf = (value: unknown): ModListType | null => LIST_TYPES.find(type => type === value) ?? null
/** 没写装的是什么时，看编号是不是四种之一，都不是就当作歌 */
export const typeOfKind = ({ id, type }: ModListKind): ModListType => listTypeOf(type) ?? listTypeOf(id) ?? 'songs'

/** `editable` 为假的是别人的歌单，只能听。`saved` 是 null 说明模组没说有没有收藏，`group` 是模组给的分组 */
export interface ModPlaylist {
  modId: string
  id: string
  title: string
  description: string
  coverUrl: string
  songCount: number | null
  editable: boolean
  creator: string
  playCount: number | null
  saved: boolean | null
  group: string
}

export interface ModAlbum {
  modId: string
  id: string
  title: string
  artist: string
  artists: { id: string, name: string }[]
  coverUrl: string
  description: string
  songCount: number | null
  date: string
  badges: ModBadge[]
}

/** `detail` 是名字下面的一行小字 */
export interface ModArtist { modId: string, id: string, name: string, coverUrl: string, detail: string }

/** `facts` 是名字下面的几项数字，`tabs` 是下面能切换的内容 */
export interface ModArtistPage {
  artist: ModArtist
  backdropUrl: string
  description: string
  facts: string[]
  followed: boolean | null
  tabs: ModListKind[]
}

/** 一页内容，四种里平时只有一种 */
export interface ModItems { songs: TrackInfo[], albums: ModAlbum[], artists: ModArtist[], playlists: ModPlaylist[] }
export interface ModPage<T = ModItems> { value: T, hasMore: boolean }

/** 探索页的一个分区。`more` 说明还能打开完整的一页 */
export interface ModSection { id: string, title: string, type: ModListType, items: ModItems, more: boolean }

export type ModCollectionKind = 'playlist' | 'album' | 'artist'
/** 一个歌单、一张专辑或者一位歌手。收藏、分享都用它说明是哪一个 */
export interface ModTarget {
  modId: string
  kind: ModCollectionKind
  id: string
  title: string
  subtitle: string
  coverUrl: string
  songCount: number | null
}

export const NO_ITEMS: ModItems = { songs: [], albums: [], artists: [], playlists: [] }

export const countItems = ({ songs, albums, artists, playlists }: ModItems): number =>
  songs.length + albums.length + artists.length + playlists.length

export function distinct<T extends { id: string }>(rows: readonly T[]): T[] {
  const seen = new Map<string, T>()
  for (const row of rows) if (!seen.has(row.id)) seen.set(row.id, row)
  return [...seen.values()]
}

/** 有的来源前后两页会重复几个，按编号去掉 */
export const joinItems = (old: ModItems, next: ModItems): ModItems => ({
  songs: distinct([...old.songs, ...next.songs]),
  albums: distinct([...old.albums, ...next.albums]),
  artists: distinct([...old.artists, ...next.artists]),
  playlists: distinct([...old.playlists, ...next.playlists]),
})

const mergeSection = (old: ModSection, next: ModSection): ModSection => ({ ...old, items: joinItems(old.items, next.items) })

/** 后一页可能接着给同一个分区，也可能是新的分区 */
export function joinSections(old: readonly ModSection[], next: readonly ModSection[]): ModSection[] {
  const sections = new Map(old.map(section => [section.id, section]))
  for (const section of next) {
    const known = sections.get(section.id)
    sections.set(section.id, known ? mergeSection(known, section) : section)
  }
  return [...sections.values()]
}

export const countSections = (sections: readonly ModSection[]): number =>
  sections.reduce((sum, section) => sum + countItems(section.items), 0)

/** 给歌单分了组时每组上面写组名，没有组的排在最前面 */
export function playlistGroups(playlists: readonly ModPlaylist[]): { group: string, playlists: ModPlaylist[] }[] {
  const groups = new Map<string, ModPlaylist[]>([['', []]])
  for (const playlist of playlists) groups.set(playlist.group, [...groups.get(playlist.group) ?? [], playlist])
  return [...groups].filter(([, members]) => members.length).map(([group, members]) => ({ group, playlists: members }))
}

export const targetOfPlaylist = ({ modId, id, title, description, creator, coverUrl, songCount }: ModPlaylist): ModTarget =>
  ({ modId, kind: 'playlist', id, title, subtitle: creator || description, coverUrl, songCount })
export const targetOfAlbum = ({ modId, id, title, artist, coverUrl, songCount }: ModAlbum): ModTarget =>
  ({ modId, kind: 'album', id, title, subtitle: artist, coverUrl, songCount })
export const targetOfArtist = ({ modId, id, name, detail, coverUrl }: ModArtist): ModTarget =>
  ({ modId, kind: 'artist', id, title: name, subtitle: detail, coverUrl, songCount: null })

type Link = Record<string, string | number | boolean | null>
/** 归属写在图片地址的末尾，交给页面和脚本的不带它 */
const bareUrl = (url: string): string | null => url.split('#')[0] || null

/** 打开一个歌单需要的几项，写进页面地址，也是交给模组按钮的内容 */
export const playlistLink = ({ id, title, description, coverUrl, songCount, editable, creator }: ModPlaylist): Link =>
  ({ id, title, description, coverUrl: bareUrl(coverUrl), songCount, editable, creator })
export const albumLink = ({ id, title, artist, coverUrl, songCount, date }: ModAlbum): Link =>
  ({ id, title, artist, coverUrl: bareUrl(coverUrl), songCount, date })
export const artistLink = ({ id, name, coverUrl, detail }: ModArtist): Link => ({ id, name, coverUrl: bareUrl(coverUrl), detail })

const routeTo = (modId: string, kind: ModCollectionKind | 'section', id: string, subject: Link) =>
  ({ name: 'mod-collection', params: { modId, kind, id }, state: { subject } })

export type ModCollectionRoute = ReturnType<typeof routeTo>
export const playlistRoute = (playlist: ModPlaylist) => routeTo(playlist.modId, 'playlist', playlist.id, playlistLink(playlist))
export const albumRoute = (album: ModAlbum) => routeTo(album.modId, 'album', album.id, albumLink(album))
export const artistRoute = (artist: ModArtist) => routeTo(artist.modId, 'artist', artist.id, artistLink(artist))
export const sectionRoute = (modId: string, { id, title, type }: ModSection) => routeTo(modId, 'section', id, { id, title, type })

/** 从收藏里打开时只知道名字和封面，能不能改要听模组的回答 */
export function targetRoute({ modId, kind, id, title, subtitle, coverUrl, songCount }: ModTarget): ModCollectionRoute {
  const cover = { id, coverUrl: bareUrl(coverUrl) }
  const subject: Record<ModCollectionKind, Link> = {
    playlist: { ...cover, title, creator: subtitle, songCount, editable: false },
    album: { ...cover, title, artist: subtitle, songCount },
    artist: { ...cover, name: title, detail: subtitle },
  }
  return routeTo(modId, kind, id, subject[kind])
}
