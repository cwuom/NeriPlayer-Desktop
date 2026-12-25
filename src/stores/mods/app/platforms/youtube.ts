// YouTube Music 账号
import { invoke } from '@tauri-apps/api/core'
import i18n from '@/i18n'
import { lyricTexts } from '@/modules/mods/app/lyrics'
import { ModFailure } from '@/modules/mods/failure'
import { fetchLyrics } from '@/modules/lyrics/lyricsFetch'
import { normalizeTrack } from '@/modules/playback/trackModel'
import { buildYoutubeHomeSections } from '@/modules/youtube/youtubeHomeLayout'
import { isYouTubePlaylistIncomplete, parseYouTubeLibraryPlaylists, parseYouTubePlaylistTracks } from '@/modules/youtube/youtubePlaylistParse'
import { useAuthStore } from '@/stores/auth'
import { useRecommendStore } from '@/stores/recommend'
import type { TrackInfo } from '@/types/track'
import { firstOf, type OwnPlaylist, type PlatformAccount, type ShelfItem } from './account'

const NAME = 'YouTube Music'
const LIKED = 'LM'

const listId = (browseId: string | number): string => String(browseId).replace(/^VL/, '')
/** 专辑的编号本来就是页面的标识 */
export const browseIdOf = (id: string): string => (/^(VL|MPRE)/.test(id) ? id : `VL${id}`)

/** 收藏的歌单和自己的混在同一份名单里，电脑上分不开 */
async function playlists(): Promise<OwnPlaylist[]> {
  const answer = await invoke<unknown>('get_user_playlists', { platform: 'youtube' })
  if (isYouTubePlaylistIncomplete(answer)) throw new ModFailure(`${NAME} did not send every page, try again later`)
  return parseYouTubeLibraryPlaylists(answer).map(({ id, name, trackCount, coverUrl }) => ({
    id: listId(id), title: name, songCount: trackCount, liked: listId(id) === LIKED, coverUrl: coverUrl || null,
  }))
}

export async function youtubeSongs(id: string): Promise<TrackInfo[]> {
  const browseId = browseIdOf(id)
  const answer = await invoke<unknown>('get_youtube_playlist_detail', { browseId })
  if (isYouTubePlaylistIncomplete(answer)) throw new ModFailure(`the playlist ${id} could not be read completely, try again later`)
  return parseYouTubePlaylistTracks(answer, { browseId })
}

async function recommended(): Promise<ShelfItem[]> {
  const recommend = useRecommendStore()
  await recommend.ensureHomeFeed(true)
  const cards = buildYoutubeHomeSections(recommend.homeFeedShelves).flatMap(section => section.playlists).filter(({ cardType }) => !cardType)
  return [...new Map(cards.map(({ id, name, subtitle, trackCount, coverUrl }) =>
    [listId(id), { id: listId(id), title: name, creator: subtitle, songCount: trackCount || null, coverUrl }])).values()]
}

const search = async (query: string): Promise<TrackInfo[]> =>
  (await invoke<unknown[]>('search', { query, platform: 'youtube' })).map(normalizeTrack)

async function lyricsOf(id: string) {
  const { source, lines } = await fetchLyrics({
    title: '', artist: '', durationSecs: 0, audioPath: null, neteaseId: null, qqSongMid: null, youtubeVideoId: id,
  })
  // 按歌名从别处搜来的不算
  return lines.length && source === 'youtube' ? lyricTexts(lines) : null
}

export const youtubeAccount: PlatformAccount = {
  id: 'youtube',
  name: () => i18n.global.t('settings.youtube_account'),
  signedIn: () => useAuthStore().youtube.loggedIn,
  playlists,
  songs: youtubeSongs,
  search,
  collections: { recommended },
  tracks: {},
  contents: { album: youtubeSongs },
  // 没有单独查一首歌的接口，用编号搜第一个就是它
  song: async id => firstOf(await search(id), `youtube:${id}`),
  lyrics: lyricsOf,
}
