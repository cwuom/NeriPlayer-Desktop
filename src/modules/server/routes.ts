// 服务器专辑、歌单、歌手详情页的地址；名称和封面随地址带过去，页面打开时就有标题
import type { RouteLocationRaw } from 'vue-router'
import type { ServerAlbum, ServerArtist } from './types'

export function serverAlbumRoute(album: ServerAlbum): RouteLocationRaw {
  return {
    name: album.playlist ? 'server-playlist' : 'server-album',
    params: { profileId: album.profileId, id: album.id },
    query: { name: album.name, artist: album.artist, cover: album.coverUrl ?? '' },
  }
}

export function serverArtistRoute(artist: ServerArtist, coverUrl = artist.coverUrl ?? ''): RouteLocationRaw {
  return {
    name: 'server-artist',
    params: { profileId: artist.profileId, id: artist.id },
    query: { name: artist.name, cover: coverUrl },
  }
}

/** 歌曲只带歌手名，没有歌手 ID：到探索页按名字找 */
export function serverArtistSearchRoute(artist: string): RouteLocationRaw {
  return { name: 'explore', query: { q: artist, platform: 'server', kind: 'artists' } }
}

export const SERVER_SETTINGS_ROUTE = {
  name: 'settings', query: { section: 'accounts', focus: 'music-servers' },
} as const
