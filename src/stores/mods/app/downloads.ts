// 模组看下载清单、下载和删除。下载和删除每次都由用户在应用的窗口里点头
import { formatOf, pickDownloads } from '@/modules/mods/app/downloads'
import { MAX_PAGE, pageAnswer, pageOf } from '@/modules/mods/app/input'
import { ModFailure } from '@/modules/mods/failure'
import type { ModAsk, ModInput, ModOperations } from '@/modules/mods/host'
import { textOf } from '@/modules/mods/read'
import { normalizeTrack } from '@/modules/playback/trackModel'
import { useDownloadStore, type DownloadedTrack } from '@/stores/download'
import type { TrackInfo } from '@/types/track'
import { modSourceOf, shareSong } from '../songs'
import { agreeToDeleteDownloads, agreeToDownload } from './consent'
import { note, pickedSongs } from './context'

const MAX_QUERY = 200
const MAX_STARTS = 200

/** 文件的位置不带进去，播放时应用自己会找到下载的那一份 */
const trackOf = ({ id, title, artist, album, durationMs, coverUrl, source }: DownloadedTrack): TrackInfo =>
  normalizeTrack({ id, title, artist, album, durationMs, coverUrl, source })

async function readyDownloads() {
  const store = useDownloadStore()
  await store.ensureDownloadsLoaded()
  return store
}

async function list(input: ModInput) {
  const page = pageOf(input)
  const found = pickDownloads((await readyDownloads()).downloads, (textOf(input.query) ?? '').slice(0, MAX_QUERY))
  return {
    ...pageAnswer(found, page, item => ({
      song: shareSong(trackOf(item)), sizeBytes: item.fileSize, format: formatOf(item.filePath), downloadedAt: item.downloadedAt,
    })),
    songs: found.length,
    sizeBytes: found.reduce((total, item) => total + item.fileSize, 0),
  }
}

async function has(input: ModInput, ask: ModAsk): Promise<boolean[]> {
  const songs = await pickedSongs(ask, input, MAX_PAGE)
  const store = await readyDownloads()
  return songs.map(({ id }) => store.isDownloaded(id))
}

const distinct = (songs: readonly TrackInfo[]): TrackInfo[] => [...new Map(songs.map(song => [song.id, song])).values()]

async function start(input: ModInput, ask: ModAsk): Promise<number> {
  const songs = await pickedSongs(ask, input, MAX_STARTS)
  const file = songs.find(song => modSourceOf(song) === 'local')
  if (file) throw new ModFailure(`${file.title} is already a file on this computer`)
  const store = await readyDownloads()
  const missing = () => distinct(songs).filter(({ id }) => !store.isDownloaded(id) && !store.isDownloading(id))
  if (!missing().length) return 0
  await agreeToDownload(ask, missing())
  const wanted = missing()
  for (const song of wanted) await store.downloadTrack(song)
  note(ask.modId, `started the download of ${wanted.length} songs`)
  return wanted.length
}

async function remove(input: ModInput, ask: ModAsk): Promise<number> {
  const songs = distinct(await pickedSongs(ask, input, MAX_PAGE))
  const store = await readyDownloads()
  const present = songs.filter(({ id }) => store.isDownloaded(id))
  if (!present.length) return 0
  await agreeToDeleteDownloads(ask, present)
  let deleted = 0
  for (const { id } of present) await store.deleteDownload(id, { silent: true }).then(() => { deleted++ }, () => {})
  note(ask.modId, `deleted ${deleted} downloaded songs`)
  // 出错的说明里可能有文件的位置
  if (!deleted) throw new ModFailure('the files could not be deleted')
  return deleted
}

export const downloadOperations: ModOperations = {
  'downloads.list': list, 'downloads.has': has, 'downloads.start': start, 'downloads.delete': remove,
}
