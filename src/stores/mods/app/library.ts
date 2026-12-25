// 用户的本地歌单。写入走界面用的那些命令，收藏还会照平时那样同步到平台账号
import { invoke } from '@tauri-apps/api/core'
import i18n from '@/i18n'
import { toBackendTrack } from '@/modules/lyrics/syncTrackPayload'
import { isFavoritesPlaylist, isSystemPlaylist, localPlaylistDisplayName, orderLocalPlaylists } from '@/modules/library/localPlaylists'
import { needFlag, needText, needTitle } from '@/modules/mods/app/input'
import { ModFailure } from '@/modules/mods/failure'
import type { ModAsk, ModInput, ModOperations } from '@/modules/mods/host'
import { modSongRefOf } from '@/modules/mods/songRef'
import { syncs } from '@/modules/mods/source/syncs'
import { normalizeTrack } from '@/modules/playback/trackModel'
import { useAuthStore } from '@/stores/auth'
import { useLikedSongsStore } from '@/stores/likedSongs'
import type { LocalPlaylistRecord } from '@/stores/localPlaylists'
import type { TrackInfo } from '@/types/track'
import { useModsStore } from '../index'
import { listedKeyOf, shareSongs } from '../songs'
import { agreeToDeletePlaylist, agreeToRemove } from './consent'
import { foundKeys, foundSongs, note, pickedSong } from './context'

const MAX_NEW_TITLE = 100
const MAX_TITLE = 200
const NO_TITLE = 'a playlist needs a title'

const t = i18n.global.t

const readPlaylists = async (): Promise<LocalPlaylistRecord[]> =>
  orderLocalPlaylists(await invoke<LocalPlaylistRecord[]>('get_home_local_playlists'))

const nameOf = (playlist: LocalPlaylistRecord): string =>
  localPlaylistDisplayName(playlist, { favorites: t('library.liked_songs'), localFiles: t('library.local_files') })

/** 交给模组的编号是文本，脚本里的数字放不下完整的编号 */
function numberOf(id: string): number {
  const number = Number(id)
  // 有几个命令只收数字，放不下时宁可说没有，也不能改到别的歌单上
  if (!Number.isSafeInteger(number)) throw new ModFailure('there is no such playlist')
  return number
}

async function playlistOf(input: ModInput): Promise<LocalPlaylistRecord> {
  const id = needText(input, 'id')
  const playlist = (await readPlaylists()).find(item => String(item.id) === id)
  if (!playlist) throw new ModFailure('there is no such playlist')
  return playlist
}

/** 应用自己的歌单不能改名也不能删 */
async function ownPlaylistOf(input: ModInput): Promise<LocalPlaylistRecord> {
  const playlist = await playlistOf(input)
  if (isSystemPlaylist(playlist)) throw new ModFailure(`${nameOf(playlist)} belongs to the app and can neither be renamed nor deleted`)
  return playlist
}

const tracksOf = async ({ id }: LocalPlaylistRecord): Promise<TrackInfo[]> =>
  (await invoke<unknown[]>('get_playlist_tracks', { id })).map(normalizeTrack)

const keyOf = (track: TrackInfo): string => track.playlistKey || track.id

const addTo = (playlistId: number, songs: readonly TrackInfo[]): Promise<number> =>
  invoke<number>('add_tracks_to_playlist', { playlistId, tracks: songs.map(toBackendTrack) })

async function create(input: ModInput, ask: ModAsk): Promise<string> {
  const name = needTitle(input, MAX_NEW_TITLE, NO_TITLE)
  const songs = Array.isArray(input.songs) && input.songs.length ? await foundSongs(ask, input) : []
  const { id } = await invoke<{ id: number }>('create_playlist', { name })
  if (songs.length) await addTo(id, songs)
  return String(id)
}

async function add(input: ModInput, ask: ModAsk): Promise<number> {
  const { id } = await playlistOf(input)
  return addTo(numberOf(id), await foundSongs(ask, input))
}

async function remove(input: ModInput, ask: ModAsk): Promise<null> {
  const playlist = await playlistOf(input)
  const wanted = await foundKeys(ask, input)
  const removed = (await tracksOf(playlist)).filter(track => wanted.has(listedKeyOf(track)))
  if (isFavoritesPlaylist(playlist)) await agreeToUnlike(ask, removed)
  const trackIds = removed.map(keyOf)
  if (trackIds.length) await invoke('remove_tracks_from_playlist', { playlistId: playlist.id, trackIds })
  return null
}

async function rename(input: ModInput): Promise<string> {
  const { id } = await ownPlaylistOf(input)
  const name = needTitle(input, MAX_TITLE, NO_TITLE)
  if (!await invoke<boolean>('rename_playlist', { id: numberOf(id), name })) throw new ModFailure('there is no such playlist')
  // 重名时应用会改一下，告诉模组最后叫什么
  return (await readPlaylists()).find(item => item.id === id)?.name ?? name
}

/** 给出的歌按给的顺序排在最前面，没提到的跟在后面，顺序不变 */
async function reorder(input: ModInput, ask: ModAsk): Promise<null> {
  const playlist = await playlistOf(input)
  const wanted = await foundKeys(ask, input)
  const tracks = await tracksOf(playlist)
  const listed = tracks.map(listedKeyOf)
  const first = [...wanted].flatMap(key => tracks.filter((_, index) => listed[index] === key))
  if (!first.length) throw new ModFailure('none of these songs are in the playlist')
  const moved = new Set(first)
  await invoke('reorder_playlist_tracks', {
    playlistId: playlist.id, orderedKeys: [...first, ...tracks.filter(track => !moved.has(track))].map(keyOf), expectedKeys: tracks.map(keyOf),
  })
  return null
}

async function deletePlaylist(input: ModInput, ask: ModAsk): Promise<null> {
  const { id, name, track_count: count } = await ownPlaylistOf(input)
  await agreeToDeletePlaylist(ask, name, count)
  if (!await invoke<boolean>('delete_playlist', { id: numberOf(id) })) throw new ModFailure('there is no such playlist')
  note(ask.modId, `deleted the playlist ${name}`)
  return null
}

/** 这首歌移出收藏时，哪个模组音源的账号里也会跟着取消喜欢。没有打开同步的是 null */
function sourceSyncedTo(track: TrackInfo): string | null {
  const ref = modSongRefOf(track)
  const mod = ref && useModsStore().find(ref.modId)
  return mod && syncs(mod, 'likes') ? mod.contributions.source?.name || mod.manifest.name : null
}

/** 点红心取消收藏时，登录着的网易云账号也会跟着取消喜欢 */
function syncedTo(track: TrackInfo): string | null {
  if (track.id.startsWith('netease:')) return useAuthStore().netease.loggedIn ? t('settings.netease_account') : null
  return sourceSyncedTo(track)
}

/** 直接从收藏歌单里移出时，模组音源的同步也会看到，等于在账号里取消喜欢 */
async function agreeToUnlike(ask: ModAsk, tracks: readonly TrackInfo[]): Promise<void> {
  const platforms = new Map<string, TrackInfo[]>()
  for (const track of tracks) {
    const platform = sourceSyncedTo(track)
    if (platform) platforms.set(platform, [...platforms.get(platform) ?? [], track])
  }
  for (const [platform, songs] of platforms) await agreeToRemove(ask, platform, null, songs)
}

async function setFavorite(input: ModInput, ask: ModAsk): Promise<null> {
  const song = await pickedSong(ask, input.song)
  const favorite = needFlag(input, 'favorite')
  const liked = useLikedSongsStore()
  if (!liked.isReady) await liked.loadLikedPlaylist()
  if (liked.isTrackLiked(song) === favorite) return null
  const platform = favorite ? null : syncedTo(song)
  if (platform) await agreeToRemove(ask, platform, null, [song])
  // 问用户的时候他可能自己点过了
  if (liked.isTrackLiked(song) !== favorite && !await liked.toggleTrack(song)) throw new ModFailure('the library could not be changed')
  return null
}

async function isFavorite(input: ModInput, ask: ModAsk): Promise<boolean> {
  const song = await pickedSong(ask, input.song)
  const liked = useLikedSongsStore()
  if (!liked.isReady) await liked.loadLikedPlaylist()
  return liked.isTrackLiked(song)
}

export const libraryOperations: ModOperations = {
  'library.playlists': async () => (await readPlaylists()).map(playlist => ({
    id: String(playlist.id), title: nameOf(playlist), songCount: playlist.track_count, favorites: isFavoritesPlaylist(playlist),
  })),
  'library.songs': async input => shareSongs(await tracksOf(await playlistOf(input))),
  'library.isFavorite': isFavorite,
  'library.setFavorite': setFavorite,
  'library.create': create,
  'library.add': add,
  'library.remove': remove,
  'library.rename': rename,
  'library.reorder': reorder,
  'library.delete': deletePlaylist,
}
