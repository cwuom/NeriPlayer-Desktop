import { describe, expect, it } from 'vitest'
import { dailyDateLabel, parseDailyHistoryDates, parseDailyPage, parseDailyReasons } from '../dailyRecommend'

const song = (id: number, extra = {}) => ({ id, name: `Song ${id}`, ar: [{ name: 'A' }], al: { name: 'B' }, dt: 1000, ...extra })

describe('daily recommend', () => {
  it('prefers the reason list and falls back to the reason on the song', () => {
    expect(parseDailyReasons({
      code: 200,
      data: {
        recommendReasons: [{ songId: 1, reason: ' 超 70% 人播放 ' }, { songId: 0, reason: 'x' }, { songId: 4, reason: null }],
        dailySongs: [
          song(1, { reason: 'ignored' }), song(2, { reason: '', recommendReason: '根据你喜欢的歌手' }),
          song(3, { reason: 'null' }), song(4, { reason: null }),
        ],
      },
    })).toEqual({ 'netease:1': '超 70% 人播放', 'netease:2': '根据你喜欢的歌手' })
    expect(parseDailyReasons(null)).toEqual({})
  })

  it('reads history pages, which use data.songs', () => {
    const page = parseDailyPage({ code: 200, data: { songs: [song(7, { reason: '小众佳作' }), song(7), song(8)] } }, 100)
    expect(page.songs.map(track => track.id)).toEqual(['netease:7', 'netease:8'])
    expect(page.reasons).toEqual({ 'netease:7': '小众佳作' })
  })

  it('reports business errors instead of an empty day', () => {
    expect(() => parseDailyPage({ code: 301 }, 100)).toThrow('api_code=301')
  })

  it('lists history dates newest first and hides them without membership', () => {
    expect(parseDailyHistoryDates({ code: 200, data: { dates: ['2026-12-14', ' 2026-12-20 ', '2026-12-14', 'bad', null] } }))
      .toEqual(['2026-12-20', '2026-12-14'])
    expect(parseDailyHistoryDates({ code: 400, data: { dates: ['2026-12-14'] } })).toEqual([])
    expect(parseDailyHistoryDates({ code: 200, data: {} })).toEqual([])
    expect(parseDailyHistoryDates(null)).toEqual([])
  })

  it('shortens dates to month and day', () => {
    expect(dailyDateLabel('2026-12-05')).toBe('12/5')
  })
})
