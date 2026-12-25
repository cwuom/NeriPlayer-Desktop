import type { RouteLocationRaw } from 'vue-router'
import { collectionWebUrl } from '@/utils/collectionLinks'
import {
  favoriteArtistRoute,
  isArtistFavoriteSource,
  type FavoritePlaylist,
} from '@/modules/library/favoriteArtists'
import { targetRoute } from '@/modules/mods/source/collections'
import { modFavoriteTarget } from '@/modules/mods/source/favorites'
import { biliArchiveKind, biliPlaylistRoute, parseBiliPlaylistReference } from '@/modules/library/biliPlaylistReference'

/// 对齐 Android LibraryScreen: 按 source 跳平台详情页懒加载曲目,
/// 无法定位平台页时才退回同步曲目快照的本地详情
export function favoriteRoute(fpl: FavoritePlaylist): RouteLocationRaw | null {
  const modTarget = modFavoriteTarget(fpl)
  if (modTarget) return targetRoute(modTarget)
  if (isArtistFavoriteSource(fpl.source)) {
    return favoriteArtistRoute(fpl)
  }
  switch (fpl.source) {
    case 'netease':
      return { name: 'netease-playlist', params: { id: fpl.id } }
    case 'neteaseAlbum':
      return { name: 'netease-album', params: { id: fpl.id } }
    case 'youtubeMusic': {
      const browseId = fpl.browseId || (fpl.playlistId ? `VL${fpl.playlistId}` : '')
      if (browseId) {
        return { name: 'youtube-playlist', params: { browseId } }
      }
      break
    }
    case 'bili': {
      // 合集、视频列表不是收藏夹，按收藏夹 id 去查只会拿到空的默认收藏夹
      const reference = parseBiliPlaylistReference(fpl.browseId)
      const target = biliPlaylistRoute({
        id: fpl.id, kind: reference?.kind, mid: reference?.mid,
        name: fpl.name, coverUrl: fpl.coverUrl, trackCount: fpl.trackCount, uploader: fpl.subtitle,
      })
      if (target) {
        return target
      }
      break
    }
  }
  return { name: 'favorite-playlist', params: { id: fpl.id } }
}

/** 右键菜单「复制链接 / 在浏览器中打开」用的网页地址；本地兜底的收藏不编造外部地址 */
export function favoriteWebUrl(fpl: FavoritePlaylist): string | undefined {
  let webUrl: string | undefined
  if (fpl.source === 'netease' || fpl.source === 'neteaseAlbum' || fpl.source === 'neteaseArtist') {
    webUrl = collectionWebUrl('netease', fpl.source === 'neteaseAlbum' ? 'album' : fpl.source === 'neteaseArtist' ? 'artist' : 'playlist', fpl.id)
  } else if (fpl.source === 'biliArtist') {
    webUrl = collectionWebUrl('bilibili', 'artist', fpl.id)
  } else if (fpl.source === 'youtubeMusicArtist') {
    webUrl = collectionWebUrl('youtube', 'artist', fpl.browseId)
  } else if (fpl.source === 'youtubeMusic') {
    webUrl = collectionWebUrl('youtube', 'playlist', fpl.playlistId || fpl.browseId)
  } else if (fpl.source === 'bili') {
    const reference = parseBiliPlaylistReference(fpl.browseId)
    webUrl = biliPlaylistWebUrl(reference?.kind, fpl.id, reference?.mid)
  }
  return webUrl
}

/// B 站歌单的网页地址：合集 / 视频列表在 UP 主空间下，缺 mid 时不编造地址；收藏夹走 medialist
export function biliPlaylistWebUrl(kind: string | null | undefined, id: string | number, mid?: string | null): string | undefined {
  const archive = biliArchiveKind(kind)
  if (!archive) return collectionWebUrl('bilibili', 'playlist', id) || undefined
  const fid = String(id)
  const owner = String(mid ?? '')
  if (!/^[1-9]\d*$/.test(owner) || !/^[1-9]\d*$/.test(fid)) return undefined
  return `https://space.bilibili.com/${owner}/lists/${fid}?type=${archive === 'series' ? 'series' : 'season'}`
}
