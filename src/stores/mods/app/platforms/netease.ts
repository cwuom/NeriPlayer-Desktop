// 网易云账号
import { invoke } from '@tauri-apps/api/core'
import i18n from '@/i18n'
import { lyricTexts } from '@/modules/mods/app/lyrics'
import { ModFailure } from '@/modules/mods/failure'
import { normalizeHomeSection } from '@/modules/library/neteaseHome'
import { fetchLyrics } from '@/modules/lyrics/lyricsFetch'
import { fetchNeteaseCloudPage, loadNeteaseCloudPages } from '@/modules/netease/cloudSongs'
import { resolveNeteaseSyncId, syncTracksToNetease } from '@/modules/netease/playlistSync'
import { normalizeTrack } from '@/modules/playback/trackModel'
import { useAuthStore } from '@/stores/auth'
import { useRecommendStore } from '@/stores/recommend'
import type { TrackInfo } from '@/types/track'
import { asArray, dig } from '@/utils/json'
import { firstOf, numberId, type OwnPlaylist, type PlatformAccount, type ShelfItem } from './account'

const NAME = 'NetEase'
const MOST = 10_000
/** 平台自己的「我喜欢的音乐」 */
const LIKED_TYPE = 5

const textOf = (value: unknown): string => (value === undefined || value === null ? '' : String(value))
const cover = (value: unknown): string | null => {
  const url = textOf(value).replace(/^http:\/\//i, 'https://')
  return url.startsWith('https://') ? url : null
}

const songsIn = (answer: unknown): TrackInfo[] => normalizeHomeSection(answer, 'songs', MOST).songs

/** 后面几批没取到时后端照样给出已有的。少了的歌会被模组当成删掉的，所以不能当完整的给 */
async function playlistSongs(id: string): Promise<TrackInfo[]> {
  const answer = await invoke<unknown>('get_netease_playlist_detail', { playlistId: numberId(id, 'a playlist') })
  if (dig(answer, '_neriTracksIncomplete') === true) throw new ModFailure(`${NAME} did not send every song of the playlist, try again later`)
  return songsIn(answer)
}

/** 接口把自己建的和收藏的放在一起 */
async function listed(saved: boolean): Promise<unknown[]> {
  const answer = await invoke<unknown>('get_user_playlists', { platform: 'netease' })
  const playlists = dig(answer, 'playlist')
  if (!Array.isArray(playlists)) throw new ModFailure(`${NAME} sent no list of playlists`)
  return playlists.filter(playlist => (dig(playlist, 'subscribed') === true) === saved)
}

const asOwn = (playlist: unknown): OwnPlaylist => ({
  id: textOf(dig(playlist, 'id')),
  title: textOf(dig(playlist, 'name')),
  songCount: Number(dig(playlist, 'trackCount')) || 0,
  liked: dig(playlist, 'specialType') === LIKED_TYPE,
  coverUrl: cover(dig(playlist, 'coverImgUrl')),
})

const asSaved = (playlist: unknown): ShelfItem => ({ ...asOwn(playlist), creator: textOf(dig(playlist, 'creator', 'nickname')) })

const asAlbum = (album: unknown): ShelfItem => ({
  id: textOf(dig(album, 'id')),
  title: textOf(dig(album, 'name')),
  creator: asArray(dig(album, 'artists')).map(artist => textOf(dig(artist, 'name'))).join(' / '),
  songCount: Number(dig(album, 'size')) || 0,
  coverUrl: cover(dig(album, 'picUrl')),
})

const ALBUMS_PER_PAGE = 50

/** 接口一次只给一页。翻页途中列表变了，同一张专辑可能来两次 */
async function savedAlbums(): Promise<ShelfItem[]> {
  const albums = new Map<string, ShelfItem>()
  for (let offset = 0; ;) {
    const answer = await invoke<unknown>('get_user_stared_albums', { offset, limit: ALBUMS_PER_PAGE })
    const page = dig(answer, 'data')
    if (!Array.isArray(page)) throw new ModFailure(`${NAME} sent no list of albums`)
    const before = albums.size
    page.map(asAlbum).forEach(album => albums.set(album.id, album))
    if (dig(answer, 'hasMore') !== true) return [...albums.values()]
    if (albums.size === before) throw new ModFailure(`${NAME} did not send every album, try again later`)
    offset += page.length
  }
}

async function recommended(): Promise<ShelfItem[]> {
  const answer = await invoke<unknown>('get_netease_home_section', { source: 'daily_resource' })
  return normalizeHomeSection(answer, 'playlists', MOST).playlists
    .map(({ id, name, trackCount, coverUrl }) => ({ id, title: name, songCount: trackCount, coverUrl }))
}

async function cloudSongs(): Promise<TrackInfo[]> {
  let songs: TrackInfo[] = []
  let whole = true
  await loadNeteaseCloudPages(fetchNeteaseCloudPage, ({ tracks, incomplete }) => {
    songs = tracks
    whole = !incomplete
  }, () => true)
  if (!whole) throw new ModFailure(`${NAME} did not send every page, try again later`)
  return songs
}

async function lyricsOf(id: string) {
  const { source, lines } = await fetchLyrics({
    title: '', artist: '', durationSecs: 0, audioPath: null, neteaseId: numberId(id, 'a song'), qqSongMid: null, youtubeVideoId: null,
  })
  // 按歌名从别处搜来的不算
  return lines.length && source === 'netease' ? lyricTexts(lines) : null
}

const songId = (song: TrackInfo): number => {
  const id = resolveNeteaseSyncId(song)
  if (id === null) throw new ModFailure(`${song.title} is not a song from ${NAME}`)
  return id
}

const REFUSALS: Partial<Record<string, string>> = {
  no_supported_songs: `none of these songs can be added on ${NAME}`,
  login_required: `not signed in to ${NAME}`,
  compare_failed: `${NAME} did not send the playlist, try again later`,
}

async function add(id: string, songs: TrackInfo[]): Promise<number> {
  const target = numberId(id, 'a playlist')
  const { added, failed, message, rejectionMessage } = await syncTracksToNetease(songs, target)
  const refusal = message && REFUSALS[message]
  if (refusal) throw new ModFailure(refusal)
  if (!added && failed) throw new ModFailure(rejectionMessage || `${NAME} did not confirm the songs, look at the playlist before trying again`)
  return added
}

async function setLiked(song: TrackInfo, liked: boolean): Promise<void> {
  if (!await useRecommendStore().toggleLikeSong(songId(song), liked)) throw new ModFailure(`${NAME} refused the change`)
}

export const neteaseAccount: PlatformAccount = {
  id: 'netease',
  name: () => i18n.global.t('settings.netease_account'),
  signedIn: () => useAuthStore().netease.loggedIn,
  playlists: async () => (await listed(false)).map(asOwn),
  songs: playlistSongs,
  search: async query => (await invoke<unknown[]>('search', { query, platform: 'netease' })).map(normalizeTrack),
  collections: { playlists: async () => (await listed(true)).map(asSaved), albums: savedAlbums, recommended },
  tracks: { daily: async () => songsIn(await invoke<unknown>('get_recommended_songs')), cloud: cloudSongs },
  contents: { album: async id => songsIn(await invoke<unknown>('get_album_detail', { albumId: numberId(id, 'an album') })) },
  song: async id => firstOf(songsIn(await invoke<unknown>('get_netease_song_detail', { songId: numberId(id, 'a song') })), `netease:${id}`),
  lyrics: lyricsOf,
  add,
  setLiked,
}
