// 模组看收听记录，只能读。数字和统计页是同一份
import { invoke } from '@tauri-apps/api/core'
import { MAX_PAGE, pageAnswer, pageOf } from '@/modules/mods/app/input'
import {
  dayText, historyQueryOf, historySummary, playedAlbums, playedArtists, playedDays, playedRecords, playedSongs, playsOf,
  type HistoryQuery, type PlayedDayRow, type PlayedHistory, type PlayedRow,
} from '@/modules/mods/app/history'
import { inParallel } from '@/modules/mods/app/parallel'
import type { ModAsk, ModInput, ModOperations } from '@/modules/mods/host'
import { toBackendTrack } from '@/modules/lyrics/syncTrackPayload'
import type { StatsRank } from '@/modules/library/playbackStatsInsights'
import { fetchPlaybackStatTracks } from '@/modules/playback/playbackStatTracks'
import { normalizeTrack } from '@/modules/playback/trackModel'
import type { TrackInfo } from '@/types/track'
import { publicCover, shareSong } from '../songs'
import { pickedSongs } from './context'

const PARALLEL = 8

const load = ({ from, to }: Pick<HistoryQuery, 'from' | 'to'>): Promise<PlayedHistory> =>
  invoke<PlayedHistory>('query_playback_history', { fromDay: from, toDay: to })

/** 旧记录可能还原不出能放的歌，这时只有歌名 */
const nameOnly = (row: PlayedRow): TrackInfo => ({
  id: row.identityKey, title: row.name, artist: row.artist, album: row.album, durationMs: 0, coverUrl: row.coverUrl ?? '', audioUrl: '',
})

/** 只还原这一页用到的歌 */
async function songsOf(rows: readonly PlayedRow[]): Promise<Map<string, TrackInfo>> {
  const keys = [...new Set(rows.map(row => row.identityKey))]
  const tracks = keys.length ? await fetchPlaybackStatTracks(keys) : []
  return new Map(keys.flatMap((key, index) => (tracks[index] ? [[key, normalizeTrack(tracks[index])] as const] : [])))
}

async function songPage<T extends PlayedRow>(all: readonly T[], input: ModInput, more: (row: T) => object = () => ({})) {
  const { items, next } = pageAnswer(all, pageOf(input), row => row)
  const songs = await songsOf(items)
  return { items: items.map(row => ({ ...more(row), song: shareSong(songs.get(row.identityKey) ?? nameOnly(row)), ...playsOf(row) })), next }
}

const describeRank = (rank: StatsRank) => ({
  name: rank.name, songs: rank.trackCount, plays: rank.totalPlayCount, listenMs: rank.totalListenMs, coverUrl: publicCover(rank.coverUrl ?? ''),
})

const read = <T>(answer: (history: PlayedHistory, query: HistoryQuery, input: ModInput) => T) => async (input: ModInput) => {
  const query = historyQueryOf(input)
  return answer(await load(query), query, input)
}

async function playsOfSongs(input: ModInput, ask: ModAsk) {
  const songs = await pickedSongs(ask, input, MAX_PAGE)
  const answers = await inParallel(songs, PARALLEL, track => invoke<PlayedRow | null>('get_track_playback_stat', { track: toBackendTrack(track) }))
  return answers.map((answer) => {
    if ('error' in answer) throw answer.error
    return answer.value && playsOf(answer.value)
  })
}

export const historyOperations: ModOperations = {
  'history.summary': read(historySummary),
  'history.records': read((history, _, input) =>
    songPage<PlayedDayRow>(playedRecords(history), input, row => ({ day: dayText(new Date(row.dayStartAt)) }))),
  'history.songs': read((history, query, input) => songPage(playedSongs(history, query), input)),
  'history.artists': read((history, query, input) => pageAnswer(playedArtists(history, query), pageOf(input), describeRank)),
  'history.albums': read((history, query, input) => pageAnswer(playedAlbums(history, query), pageOf(input), describeRank)),
  'history.days': read((history, _, input) => pageAnswer(playedDays(history), pageOf(input), day => day)),
  'history.of': playsOfSongs,
}
