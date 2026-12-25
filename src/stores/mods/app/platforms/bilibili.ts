// 哔哩哔哩账号。收藏夹就是歌单，里面的每个视频是一首歌
import { invoke } from '@tauri-apps/api/core'
import i18n from '@/i18n'
import { loadBiliFavoriteFolder, nextBiliDetailLoadId } from '@/modules/bilibili/biliFavoriteFolder'
import { getBiliAccountMid, loadBiliWatchLater } from '@/modules/bilibili/biliWatchLater'
import { parseBiliLibraryPlaylists } from '@/modules/library/biliLibraryPlaylists'
import { biliArchiveKind } from '@/modules/library/biliPlaylistReference'
import { ModFailure } from '@/modules/mods/failure'
import type { BiliVideoInfo } from '@/modules/playback/biliVideoParts'
import { normalizeTrack } from '@/modules/playback/trackModel'
import { useAuthStore } from '@/stores/auth'
import type { TrackInfo } from '@/types/track'
import { numberId, type PlatformAccount, type ShelfItem } from './account'

const NAME = 'Bilibili'
const SEASON = 'season:'
const SERIES = 'series:'
const MAX_PAGES = 200

const incomplete = () => new ModFailure(`${NAME} did not send every page, try again later`)

const folders = async () => parseBiliLibraryPlaylists(await invoke<unknown>('get_user_playlists', { platform: 'bilibili' }))
type Folder = Awaited<ReturnType<typeof folders>>[number]

/** 视频合集和收藏夹各编各的号，合集的前面加上种类 */
const folderId = ({ id, kind }: Pick<Folder, 'id' | 'kind'>): string =>
  `${{ COLLECTION: SEASON, SERIES }[kind as string] ?? ''}${id}`

const asShelfItem = (folder: Folder): ShelfItem => ({
  id: folderId(folder), title: folder.name, creator: folder.uploader, songCount: folder.trackCount, coverUrl: folder.coverUrl || null,
})

async function folderVideos(id: string): Promise<TrackInfo[]> {
  const loaded = await loadBiliFavoriteFolder(numberId(id, 'a playlist'), nextBiliDetailLoadId(), () => true)
  if (!loaded || loaded.missingPages || loaded.capped) throw incomplete()
  return loaded.tracks
}

/** 读合集要用发布者的编号，那不该交给模组，所以每次从账号里重新找 */
export async function savedSeason(id: string): Promise<Folder> {
  const season = (await folders()).find(folder => folder.kind !== 'CREATED_FAVORITE' && folderId(folder) === id)
  if (!season) throw new ModFailure(`${id} is not among the saved collections`)
  return season
}

async function seasonVideos(id: string): Promise<TrackInfo[]> {
  if (!id.includes(':')) return folderVideos(id)
  const { id: contentId, mid, kind, uploader } = await savedSeason(id)
  const videos: TrackInfo[] = []
  for (let page = 1; page <= MAX_PAGES; page++) {
    const loaded = await invoke<{ tracks: unknown[], hasMore: boolean }>('get_bili_artist_collection', {
      mid: Number(mid), contentId: Number(contentId), kind: biliArchiveKind(kind), page,
    })
    videos.push(...loaded.tracks.map(normalizeTrack).map(track => ({ ...track, artist: track.artist || uploader || '' })))
    if (!loaded.hasMore) return videos
  }
  throw incomplete()
}

async function watchLater(): Promise<TrackInfo[]> {
  const mid = await getBiliAccountMid()
  if (mid === null) throw new ModFailure(`not signed in to ${NAME}`)
  const loaded = await loadBiliWatchLater(mid, nextBiliDetailLoadId(), () => true, () => {})
  if (!loaded || loaded.incomplete) throw incomplete()
  return loaded.tracks
}

async function video(id: string): Promise<TrackInfo | null> {
  const bvid = id.startsWith('BV') ? id : null
  const info = await invoke<BiliVideoInfo>('get_bili_video_info', { bvid, avid: bvid ? null : numberId(id, 'a video') })
  if (!info.bvid) return null
  return normalizeTrack({
    id: `bilibili:${info.bvid}`, title: info.title, artist: info.owner, durationMs: info.duration * 1_000, coverUrl: info.cover, source: 'bilibili',
  })
}

export const bilibiliAccount: PlatformAccount = {
  id: 'bilibili',
  name: () => i18n.global.t('settings.bilibili_account'),
  signedIn: () => useAuthStore().bilibili.loggedIn,
  playlists: async () => (await folders()).filter(({ kind }) => kind === 'CREATED_FAVORITE')
    .map(({ id, name, trackCount, coverUrl }) => ({ id: String(id), title: name, songCount: trackCount, liked: false, coverUrl: coverUrl || null })),
  songs: folderVideos,
  search: async query => (await invoke<unknown[]>('search', { query, platform: 'bilibili' })).map(normalizeTrack),
  collections: { playlists: async () => (await folders()).filter(({ kind }) => kind !== 'CREATED_FAVORITE').map(asShelfItem) },
  tracks: { later: watchLater },
  contents: { playlist: seasonVideos },
  song: video,
}
