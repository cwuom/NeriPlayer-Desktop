// 侧栏的歌单列表：最近打开过的在前，后面接各平台自己的歌单
import type { CollectionMenuTarget } from '@/utils/collectionLinks'
import { collectionWebUrl } from '@/utils/collectionLinks'
import { continuePlaylistRoute, type ContinuePlaylist } from './homeContinue'
import { platformPlaylistFavoriteTarget, type PlatformPlaylistSummary, type PlaylistFavoriteTarget } from './playlistFavorite'

export interface SidebarPlaylist {
  key: string
  name: string
  coverUrl: string
  trackCount: number
  target: CollectionMenuTarget
  /** 本地歌单、歌手等不能收藏的内容为 null */
  favorite: PlaylistFavoriteTarget | null
}

interface PlaylistLocation { path: string; query: Readonly<Record<string, unknown>> }

/** B 站的收藏夹、合集、视频列表各自编号，同一个路径靠 kind 和 mid 区分；其余参数只是标题、封面等显示信息 */
export function samePlaylistPage(left: PlaylistLocation, right: PlaylistLocation): boolean {
  return left.path === right.path
    && ['kind', 'mid'].every(key => String(left.query[key] ?? '') === String(right.query[key] ?? ''))
}

/** 最多列这么多；完整的在音乐库里看 */
export const SIDEBAR_PLAYLIST_LIMIT = 40

export function platformPlaylistTarget(platform: string | undefined, rawId: string | number): CollectionMenuTarget {
  const id = String(rawId)
  if (platform === 'bilibili') {
    return { route: { name: 'bili-playlist', params: { mediaId: id } }, webUrl: collectionWebUrl('bilibili', 'playlist', id) }
  }
  if (platform === 'youtube') {
    return { route: { name: 'youtube-playlist', params: { browseId: id } }, webUrl: collectionWebUrl('youtube', 'playlist', id) }
  }
  return { route: { name: 'netease-playlist', params: { id } }, webUrl: collectionWebUrl('netease', 'playlist', id) }
}

function fromContinue(playlist: ContinuePlaylist): SidebarPlaylist | null {
  const route = continuePlaylistRoute(playlist)
  if (!route) return null
  const { key, name, coverUrl, trackCount } = playlist
  const isNetease = playlist.source.toLowerCase() === 'netease'
  return {
    key, name, coverUrl, trackCount,
    target: isNetease ? platformPlaylistTarget('netease', playlist.id) : { route },
    favorite: isNetease ? platformPlaylistFavoriteTarget('netease', playlist) : null,
  }
}

function fromPlatform(platform: string, playlist: PlatformPlaylistSummary): SidebarPlaylist {
  return {
    key: `${platform === 'youtube' ? 'youtubeMusic' : platform}:${playlist.id}`,
    name: playlist.name,
    coverUrl: playlist.coverUrl ?? '',
    trackCount: playlist.trackCount ?? 0,
    target: platformPlaylistTarget(platform, playlist.id),
    favorite: platformPlaylistFavoriteTarget(platform, playlist),
  }
}

/** 同一个歌单在两边都有时只留最近打开的那条；名字相同也算同一个，跨平台导入的歌单常常重名 */
export function buildSidebarPlaylists(
  recent: readonly ContinuePlaylist[],
  owned: Readonly<Record<string, readonly PlatformPlaylistSummary[]>>,
  limit = SIDEBAR_PLAYLIST_LIMIT,
): SidebarPlaylist[] {
  const items: SidebarPlaylist[] = []
  const keys = new Set<string>()
  const names = new Set<string>()
  const add = (item: SidebarPlaylist | null, uniqueName: boolean) => {
    if (!item || items.length >= limit || keys.has(item.key) || (uniqueName && names.has(item.name))) return
    keys.add(item.key)
    names.add(item.name)
    items.push(item)
  }
  for (const playlist of recent) add(fromContinue(playlist), false)
  for (const [platform, playlists] of Object.entries(owned)) {
    for (const playlist of playlists) add(fromPlatform(platform, playlist), true)
  }
  return items
}

/**
 * 点开一个歌单就会更新它的打开时间。照新顺序重排的话，刚点的那一行会从光标下跳走，
 * 所以已经在列表里的保持原位，只把新出现的放到最前面；下次启动再按最新顺序排
 */
export function keepListedOrder<T extends { key: string }>(listed: readonly string[], items: readonly T[]): T[] {
  if (!listed.length) return [...items]
  const position = new Map(listed.map((key, index) => [key, index]))
  const fresh = items.filter(item => !position.has(item.key))
  const known = items.filter(item => position.has(item.key))
  return [...fresh, ...known.sort((left, right) => position.get(left.key)! - position.get(right.key)!)]
}
