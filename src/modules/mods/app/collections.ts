// 应用里的歌单、专辑和歌手，写成交给模组的样子。编号和模组自己读到的一致
// 只有本地的歌手和自建服务器上的没有能公开的编号，换成一串只用来认出是同一个的字符
import { parseBiliPlaylistReference } from '@/modules/library/biliPlaylistReference'
import type { FavoritePlaylist } from '@/modules/library/favoriteArtists'
import type { PlaylistFavoriteTarget } from '@/modules/library/playlistFavorite'
import type { ServerAlbum, ServerArtist } from '@/modules/server/types'
import type { MenuCollection } from '@/utils/collectionLinks'
import { digest } from '../digest'
import type { ModTarget } from '../source/collections'
import { modFavoriteTarget } from '../source/favorites'

const SAVED_SOURCES: Record<string, Pick<MenuCollection, 'platform' | 'kind'>> = {
  netease: { platform: 'netease', kind: 'playlist' },
  neteaseAlbum: { platform: 'netease', kind: 'album' },
  neteaseArtist: { platform: 'netease', kind: 'artist' },
  bili: { platform: 'bilibili', kind: 'playlist' },
  biliArtist: { platform: 'bilibili', kind: 'artist' },
  youtubeMusic: { platform: 'youtube', kind: 'playlist' },
  youtubeMusicArtist: { platform: 'youtube', kind: 'artist' },
}

export const biliNumber = (kind: string | null | undefined, id: string | number): string =>
  `${kind === 'COLLECTION' ? 'season:' : kind === 'SERIES' ? 'series:' : ''}${id}`

/** YouTube 的收藏里没有写是歌单还是专辑，按编号认 */
const isYouTubeAlbum = (id: string): boolean => /^(MPRE|OLAK5uy)/.test(id)

type Named = Pick<MenuCollection, 'title' | 'coverUrl' | 'creator' | 'songCount'>

export function youtubeCollection(browseId: string, playlistId: string | undefined, about: Named): MenuCollection {
  const id = playlistId || browseId.replace(/^VL/, '')
  return { platform: 'youtube', kind: isYouTubeAlbum(browseId) || isYouTubeAlbum(id) ? 'album' : 'playlist', id, ...about }
}

type SavedCollection = Pick<PlaylistFavoriteTarget, 'source' | 'id' | 'name' | 'coverUrl' | 'trackCount' | 'subtitle' | 'browseId' | 'playlistId' | 'biliKind'>

function savedOnYouTube({ browseId = '', playlistId }: SavedCollection, kind: MenuCollection['kind'], about: Named): MenuCollection | null {
  if (kind === 'playlist') return browseId || playlistId ? youtubeCollection(browseId, playlistId, about) : null
  return browseId ? { platform: 'youtube', kind, id: browseId, ...about } : null
}

/** 能收藏的歌单和专辑都带着名字和编号，菜单里直接用它 */
export function collectionOf(favorite: SavedCollection | null | undefined): MenuCollection | null {
  const place = favorite && SAVED_SOURCES[favorite.source]
  if (!favorite || !place) return null
  const about = { title: favorite.name, coverUrl: favorite.coverUrl, creator: favorite.subtitle, songCount: favorite.trackCount }
  if (place.platform === 'youtube') return savedOnYouTube(favorite, place.kind, about)
  const id = biliNumber(favorite.biliKind, favorite.id ?? '')
  return id ? { ...place, id, ...about } : null
}

export const modCollection = ({ modId, kind, id, title, subtitle, coverUrl, songCount }: ModTarget): MenuCollection =>
  ({ platform: modId, kind, id, title, coverUrl, creator: subtitle, songCount: songCount ?? undefined })

/** 媒体库里收藏的一项，模组的歌单也能收进去 */
export function savedCollection(saved: FavoritePlaylist): MenuCollection | null {
  const target = modFavoriteTarget(saved)
  return target ? modCollection(target) : collectionOf({ ...saved, source: saved.source as SavedCollection['source'], biliKind: parseBiliPlaylistReference(saved.browseId)?.kind })
}

export const localPlaylist = (playlist: { id: string | number, track_count: number, cover_url: string | null }, title: string): MenuCollection =>
  ({ platform: 'local', kind: 'playlist', id: String(playlist.id), title, coverUrl: playlist.cover_url, songCount: playlist.track_count })

export const localArtist = (name: string, songCount: number): MenuCollection =>
  ({ platform: 'local', kind: 'artist', id: digest(`artist\n${name}`), title: name, songCount })

export const serverCollection = ({ playlist, profileId, id, name, artist, songCount }: ServerAlbum): MenuCollection => {
  const kind = playlist ? 'playlist' : 'album'
  return { platform: 'server', kind, id: digest(`${kind}\n${profileId}\n${id}`), title: name, creator: artist, songCount }
}

export const serverArtist = ({ profileId, id, name }: ServerArtist): MenuCollection =>
  ({ platform: 'server', kind: 'artist', id: digest(`artist\n${profileId}\n${id}`), title: name })
