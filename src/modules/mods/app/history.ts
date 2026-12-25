// 收听统计按天的明细，整理成模组要的几种样子。和统计页看到的是同一份数字
import { rankStatAlbums, rankStatArtists, sortStatTracks, type StatRecord, type StatsRank, type StatsSortMode } from '@/modules/library/playbackStatsInsights'
import { ModFailure } from '../failure'
import type { ModInput } from '../host'
import { textOf } from '../read'
import { wholeOrNull } from './input'

export type PlayedRow = StatRecord
export interface PlayedDayRow extends StatRecord {
  /** 本地时区当天零点 */
  dayStartAt: number
}

/** 后端 `query_playback_history` 的回答。`days` 只有还留着的那些天，`stats` 是从装上到现在的总数 */
export interface PlayedHistory {
  stats: PlayedRow[]
  days: PlayedDayRow[]
  hourListenMs: number[]
}

export interface HistoryQuery {
  /** 头尾两天都算在内，null 是不限 */
  from: string | null
  to: string | null
  sort: keyof typeof SORTS
}

const SORTS = { plays: 'play_count', time: 'listen_time', recent: 'recent', first: 'first_played' } as const satisfies Record<string, StatsSortMode>
const MAX_DAYS = 36_600

const isSort = (value: string): value is HistoryQuery['sort'] => Object.prototype.hasOwnProperty.call(SORTS, value)

export function dayText(date: Date): string {
  const part = (value: number, length = 2) => String(value).padStart(length, '0')
  return `${part(date.getFullYear(), 4)}-${part(date.getMonth() + 1)}-${part(date.getDate())}`
}

function dateOf(input: ModInput, name: string): string | null {
  const text = textOf(input[name])
  if (text === null) return null
  const parts = /^(\d{4})-(\d{2})-(\d{2})$/.exec(text)
  const date = parts && new Date(Number(parts[1]), Number(parts[2]) - 1, Number(parts[3]))
  if (!date || dayText(date) !== text) throw new ModFailure(`${name} must look like '2026-12-23'`)
  return text
}

function sortOf(input: ModInput): HistoryQuery['sort'] {
  const sort = textOf(input.sort) ?? 'plays'
  if (!isSort(sort)) throw new ModFailure(`unknown sort: ${sort}, use one of ${Object.keys(SORTS).join(', ')}`)
  return sort
}

export function historyQueryOf(input: ModInput, now = new Date()): HistoryQuery {
  const days = wholeOrNull(input, 'days', 1, MAX_DAYS)
  const sort = sortOf(input)
  if (days !== null) {
    return { from: dayText(new Date(now.getFullYear(), now.getMonth(), now.getDate() - days + 1)), to: null, sort }
  }
  const [from, to] = [dateOf(input, 'from'), dateOf(input, 'to')]
  if (from && to && from > to) throw new ModFailure('from must not be later than to')
  return { from, to, sort }
}

const earliest = (left: number, right: number): number => (left > 0 && right > 0 ? Math.min(left, right) : Math.max(left, right))

/** 同一首歌几天的合成一条，歌名封面用最近那天的 */
function mergeDays(days: readonly PlayedDayRow[]): PlayedRow[] {
  const rows = new Map<string, PlayedRow>()
  for (const day of days) {
    const known = rows.get(day.identityKey)
    if (!known) {
      rows.set(day.identityKey, { ...day })
      continue
    }
    rows.set(day.identityKey, {
      ...(day.lastPlayedAt >= known.lastPlayedAt ? day : known),
      totalListenMs: known.totalListenMs + day.totalListenMs,
      playCount: known.playCount + day.playCount,
      firstPlayedAt: earliest(known.firstPlayedAt, day.firstPlayedAt),
      lastPlayedAt: Math.max(known.lastPlayedAt, day.lastPlayedAt),
    })
  }
  return [...rows.values()]
}

const played = (row: PlayedRow): boolean => row.playCount > 0 || row.totalListenMs > 0

/** 这段时间里的歌。没有限定时间时用总数，按天的明细只留一年多 */
export function playedSongs(history: PlayedHistory, query: HistoryQuery): PlayedRow[] {
  const rows = query.from || query.to ? mergeDays(history.days) : history.stats
  return sortStatTracks(rows.filter(played), SORTS[query.sort])
}

/** 每首歌每天一条，最近的在前 */
export const playedRecords = (history: PlayedHistory): PlayedDayRow[] =>
  history.days.filter(played).sort((a, b) => b.dayStartAt - a.dayStartAt || b.lastPlayedAt - a.lastPlayedAt)

export interface PlaysAnswer { plays: number, listenMs: number, firstAt: number | null, lastAt: number | null }

export const playsOf = (row: PlayedRow): PlaysAnswer => ({
  plays: row.playCount, listenMs: row.totalListenMs, firstAt: row.firstPlayedAt || null, lastAt: row.lastPlayedAt || null,
})

export function playedDays(history: PlayedHistory) {
  const days = new Map<number, { day: string, songs: number, plays: number, listenMs: number }>()
  for (const row of playedRecords(history)) {
    const day = days.get(row.dayStartAt) ?? { day: dayText(new Date(row.dayStartAt)), songs: 0, plays: 0, listenMs: 0 }
    day.songs++
    day.plays += row.playCount
    day.listenMs += row.totalListenMs
    days.set(row.dayStartAt, day)
  }
  return [...days.values()]
}

const byPlays = (left: StatsRank, right: StatsRank): number =>
  right.totalPlayCount - left.totalPlayCount || right.totalListenMs - left.totalListenMs

/** 按时间排的，用这一组里排得最前的那首歌的位置 */
function ranked(rows: readonly PlayedRow[], sort: HistoryQuery['sort'], rank: (rows: readonly PlayedRow[]) => StatsRank[]): StatsRank[] {
  const groups = rank(rows)
  if (sort === 'time') return groups
  if (sort === 'plays') return [...groups].sort(byPlays)
  const places = new Map<string, number>()
  rows.forEach((row, index) => rank([row]).forEach(({ key }) => { if (!places.has(key)) places.set(key, index) }))
  return [...groups].sort((left, right) => (places.get(left.key) ?? 0) - (places.get(right.key) ?? 0))
}

export const playedArtists = (history: PlayedHistory, query: HistoryQuery): StatsRank[] =>
  ranked(playedSongs(history, query), query.sort, rows => rankStatArtists(rows, 0))
export const playedAlbums = (history: PlayedHistory, query: HistoryQuery): StatsRank[] =>
  ranked(playedSongs(history, query), query.sort, rows => rankStatAlbums(rows, 0))

const sum = (values: readonly number[]): number => values.reduce((total, value) => total + value, 0)

/** 从周一开始的七天各听了多久 */
function weekdaysOf(days: readonly PlayedDayRow[]): number[] {
  const weekdays = Array.from({ length: 7 }, () => 0)
  for (const row of days) weekdays[(new Date(row.dayStartAt).getDay() + 6) % 7] += row.totalListenMs
  return weekdays
}

export function historySummary(history: PlayedHistory, query: HistoryQuery) {
  const songs = playedSongs(history, query)
  const listenMs = sum(songs.map(row => row.totalListenMs))
  const plays = sum(songs.map(row => row.playCount))
  const days = history.days.filter(played)
  const first = songs.reduce((time, row) => earliest(time, row.firstPlayedAt), 0)
  return {
    songs: songs.length,
    artists: rankStatArtists(songs, 0).length,
    albums: rankStatAlbums(songs, 0).length,
    plays,
    listenMs,
    activeDays: new Set(days.map(row => row.dayStartAt)).size,
    firstAt: first || null,
    weekdays: weekdaysOf(days),
    hours: Array.from({ length: 24 }, (_, hour) => history.hourListenMs[hour] ?? 0),
    // 有一部分只知道总数，不知道是哪天听的
    undated: sum(days.map(row => row.totalListenMs)) < listenMs || sum(days.map(row => row.playCount)) < plays,
  }
}
