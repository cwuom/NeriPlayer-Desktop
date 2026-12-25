// 模组的歌单、专辑和歌手做成和服务器内容一样的卡片
import type { ServerCard } from '@/components/server/serverCards'
import { modCollection } from '@/modules/mods/app/collections'
import {
  albumRoute, artistRoute, playlistRoute, targetOfAlbum, targetOfArtist, targetOfPlaylist, targetRoute, typeOfKind,
  type ModAlbum, type ModArtist, type ModItems, type ModListType, type ModPlaylist, type ModTarget,
} from '@/modules/mods/source/collections'
import type { ModListKind } from '@/modules/mods/types'

const KIND_LOOKS: Record<ModListType, { icon: string, label: string }> = {
  songs: { icon: 'music_note', label: 'explore.kind_songs' }, albums: { icon: 'album', label: 'explore.kind_albums' },
  artists: { icon: 'person', label: 'explore.kind_artists' }, playlists: { icon: 'queue_music', label: 'explore.kind_playlists' },
}
/** 模组没给名字的分类用应用的叫法 */
export const kindLook = (kind: ModListKind) => KIND_LOOKS[typeOfKind(kind)]

type Translate = (key: string, params: Record<string, unknown>, plural: number) => string
const joined = (...parts: string[]): string => parts.filter(Boolean).join(' · ')
export const songCountText = (t: Translate, count: number | null): string => (count ? t('player.track_count', { count }, count) : '')

const playlistCard = (playlist: ModPlaylist, t: Translate): ServerCard => ({
  key: `playlist:${playlist.id}`, name: playlist.title, meta: joined(songCountText(t, playlist.songCount), playlist.creator),
  coverUrl: playlist.coverUrl, icon: 'queue_music', round: false, route: playlistRoute(playlist),
  subject: modCollection(targetOfPlaylist(playlist)),
})
const albumCard = (album: ModAlbum, t: Translate): ServerCard => ({
  key: `album:${album.id}`, name: album.title, meta: joined(album.artist || songCountText(t, album.songCount), album.date),
  coverUrl: album.coverUrl, icon: 'album', round: false, route: albumRoute(album),
  subject: modCollection(targetOfAlbum(album)),
})
const artistCard = (artist: ModArtist): ServerCard => ({
  key: `artist:${artist.id}`, name: artist.name, meta: artist.detail,
  coverUrl: artist.coverUrl, icon: 'person', round: true, route: artistRoute(artist),
  subject: modCollection(targetOfArtist(artist)),
})

/** 歌手排在最前面，和手机端一样 */
export const cardsOf = ({ artists, albums, playlists }: Omit<ModItems, 'songs'>, t: Translate): ServerCard[] => [
  ...artists.map(artistCard), ...albums.map(album => albumCard(album, t)), ...playlists.map(playlist => playlistCard(playlist, t)),
]

const ICONS = { playlist: 'queue_music', album: 'album', artist: 'person' }
export const targetCard = (target: ModTarget, t: Translate): ServerCard => ({
  key: `${target.kind}:${target.id}`, name: target.title, meta: target.subtitle || songCountText(t, target.songCount),
  coverUrl: target.coverUrl, icon: ICONS[target.kind], round: target.kind === 'artist', route: targetRoute(target),
  subject: modCollection(target),
})
