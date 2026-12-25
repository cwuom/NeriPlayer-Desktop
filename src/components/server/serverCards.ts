import type { RouteLocationRaw } from 'vue-router'
import { serverArtist, serverCollection } from '@/modules/mods/app/collections'
import { serverAlbumRoute, serverArtistRoute } from '@/modules/server/routes'
import type { ServerAlbum, ServerArtist } from '@/modules/server/types'
import type { MenuCollection } from '@/utils/collectionLinks'

/** 专辑、歌单、歌手共用的卡片 */
export interface ServerCard {
  key: string
  name: string
  meta: string
  coverUrl: string
  icon: string
  round: boolean
  route: RouteLocationRaw
  subject: MenuCollection
}

type Translate = (key: string, params: Record<string, unknown>, plural?: number) => string

export function albumCard(album: ServerAlbum, t: Translate): ServerCard {
  const count = album.songCount ? t('player.track_count', { count: album.songCount }, album.songCount) : ''
  return {
    key: `${album.profileId}:${album.id}`,
    name: album.name,
    // 专辑显示歌手就够了；歌单的主人多半是自己，曲目数更有用
    meta: album.playlist ? [count, album.artist].filter(Boolean).join(' · ') : album.artist || count,
    coverUrl: album.coverUrl ?? '',
    icon: album.playlist ? 'queue_music' : 'album',
    round: false,
    route: serverAlbumRoute(album),
    subject: serverCollection(album),
  }
}

/** artwork：服务器没给歌手图时，用他歌曲的封面顶替 */
export function artistCard(artist: ServerArtist, t: Translate, artwork?: Record<string, string>): ServerCard {
  const coverUrl = artist.coverUrl || artwork?.[artist.id] || ''
  return {
    key: `${artist.profileId}:${artist.id}`,
    name: artist.name,
    meta: artist.albumCount ? t('server.album_count', { count: artist.albumCount }, artist.albumCount) : '',
    coverUrl,
    icon: 'person',
    round: true,
    route: serverArtistRoute(artist, coverUrl),
    subject: serverArtist(artist),
  }
}
