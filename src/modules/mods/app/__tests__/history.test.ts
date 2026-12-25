import { describe, expect, it } from 'vitest'
import {
  dayText, historyQueryOf, historySummary, playedAlbums, playedArtists, playedDays, playedRecords, playedSongs, playsOf, type PlayedHistory,
} from '../history'

const day = (month: number, date: number) => new Date(2026, month - 1, date).getTime()
const row = (key: string, playCount: number, totalListenMs: number, at: number, artist = 'A') => ({
  identityKey: key, name: key, artist, album: 'Album', albumId: '', coverUrl: null, playCount, totalListenMs, firstPlayedAt: at, lastPlayedAt: at,
})
const history: PlayedHistory = {
  stats: [row('x', 5, 500, day(1, 1)), row('y', 1, 900, day(12, 2), 'B / A'), row('z', 0, 0, 0)],
  days: [
    { ...row('x', 1, 100, day(12, 1) + 5), dayStartAt: day(12, 1) },
    { ...row('x', 2, 200, day(12, 2) + 9), dayStartAt: day(12, 2), name: 'x2' },
    { ...row('y', 1, 900, day(12, 2) + 7, 'B / A'), dayStartAt: day(12, 2) },
  ],
  hourListenMs: [0, 1_200],
}
const all = historyQueryOf({})

describe('listening history', () => {
  it('reads the days a script asks for', () => {
    const now = new Date(2026, 11, 25, 13)
    expect(historyQueryOf({ days: 1 }, now)).toEqual({ from: '2026-12-25', to: null, sort: 'plays' })
    expect(historyQueryOf({ days: 30, sort: 'recent' }, now)).toEqual({ from: '2026-11-26', to: null, sort: 'recent' })
    expect(historyQueryOf({ from: '2026-01-02', to: '2026-01-02' })).toMatchObject({ from: '2026-01-02', to: '2026-01-02' })
    expect(() => historyQueryOf({ from: '2026-02-30' })).toThrow("from must look like '2026-12-23'")
    expect(() => historyQueryOf({ from: '2026-02-03', to: '2026-02-02' })).toThrow('from must not be later than to')
    expect(() => historyQueryOf({ sort: 'toString' })).toThrow('unknown sort: toString')
    expect(() => historyQueryOf({ days: 0 })).toThrow('days must be a whole number')
  })

  it('uses the totals unless days are named', () => {
    expect(playedSongs(history, all).map(({ identityKey, playCount }) => [identityKey, playCount])).toEqual([['x', 5], ['y', 1]])
    const some = playedSongs(history, { ...all, from: '2026-12-01' })
    expect(some[0]).toMatchObject({ identityKey: 'x', name: 'x2', playCount: 3, totalListenMs: 300 })
    expect(playsOf(some[0])).toEqual({ plays: 3, listenMs: 300, firstAt: day(12, 1) + 5, lastAt: day(12, 2) + 9 })
  })

  it('lists records and days with the newest first', () => {
    expect(playedRecords(history).map(item => [dayText(new Date(item.dayStartAt)), item.identityKey]))
      .toEqual([['2026-12-02', 'x'], ['2026-12-02', 'y'], ['2026-12-01', 'x']])
    expect(playedDays(history)[0]).toEqual({ day: '2026-12-02', songs: 2, plays: 3, listenMs: 1_100 })
  })

  it('ranks artists and albums in the order asked for', () => {
    expect(playedArtists(history, all).map(item => item.name)).toEqual(['A', 'B'])
    expect(playedArtists(history, { ...all, sort: 'first' }).map(item => item.name)).toEqual(['A', 'B'])
    const single = { ...history, stats: [row('x', 9, 900, day(1, 1)), row('y', 1, 10, day(2, 1), 'B')] }
    expect(playedArtists(single, { ...all, sort: 'recent' }).map(item => item.name)).toEqual(['B', 'A'])
    expect(playedAlbums(history, { ...all, sort: 'time' }).map(item => item.totalListenMs)).toEqual([900, 500])
  })

  it('sums everything up', () => {
    expect(historySummary(history, all)).toMatchObject({
      songs: 2, artists: 2, albums: 2, plays: 6, listenMs: 1_400, activeDays: 2, firstAt: day(1, 1), undated: true,
    })
    const summary = historySummary(history, { ...all, from: '2026-12-01' })
    expect(summary).toMatchObject({ plays: 4, undated: false })
    // 2026-12-01 是星期二
    expect(summary.weekdays).toEqual([0, 100, 1_100, 0, 0, 0, 0])
    expect(summary.hours).toHaveLength(24)
  })
})
