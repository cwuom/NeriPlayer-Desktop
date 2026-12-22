// 歌单卡片点开去哪、右键能复制哪个网页链接、能不能收藏
import type { CollectionMenuTarget } from '@/utils/collectionLinks'
import { collectionWebUrl } from '@/utils/collectionLinks'
import { continuePlaylistRoute, type ContinuePlaylist } from './homeContinue'
import { platformPlaylistFavoriteTarget, type PlaylistFavoriteTarget } from './playlistFavorite'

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

/** 「继续播放」里的一项：网易云歌单能收藏、有网页链接，其余只能打开；打不开的返回 null */
export function continuePlaylistTarget(playlist: ContinuePlaylist): {
  target: CollectionMenuTarget
  favorite: PlaylistFavoriteTarget | null
} | null {
  if (playlist.source.toLowerCase() === 'netease') {
    return {
      target: platformPlaylistTarget('netease', playlist.id),
      favorite: platformPlaylistFavoriteTarget('netease', playlist),
    }
  }
  const route = continuePlaylistRoute(playlist)
  return route && { target: { route }, favorite: null }
}
