import { beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope } from 'vue'
import { TODAY, useNeteaseHomeList } from '@/composables/useNeteaseHomeList'
import type { NeteaseHomeSource } from '@/modules/library/neteaseHome'
import { deferred, flushPromises } from '@/stores/__tests__/storeTestUtils'
import type { TrackInfo } from '@/types/track'

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke }))
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }) }))

const song = (id: number) => ({ id, name: `song ${id}`, ar: [{ name: 'A' }], al: { name: 'B' }, dt: 1000 })
const day = (...songs: number[]) => ({ code: 200, data: { dailySongs: songs.map(song), recommendReasons: [{ songId: songs[0], reason: 'why' }] } })

let responses: Record<string, unknown>

beforeEach(() => {
  responses = {
    today: day(1, 2),
    dates: { code: 200, data: { dates: ['2026-12-18', '2026-12-20'] } },
    '2026-12-20': day(3),
    '2026-12-18': day(4),
  }
  mocks.invoke.mockReset().mockImplementation(async (command: string, args?: { date?: string }) => {
    const response = responses[command === 'get_netease_daily_history_dates' ? 'dates' : args?.date ?? 'today']
    if (response instanceof Error) throw response
    return response
  })
})

function setup(source: NeteaseHomeSource = 'daily_recommend', seed: { songs: TrackInfo[]; playlists: [] } = { songs: [], playlists: [] }) {
  const failures: unknown[] = []
  const list = effectScope().run(() => useNeteaseHomeList(source, () => seed, error => failures.push(error)))!
  return { ...list, failures, ids: () => list.content.value.songs.map(track => track.id) }
}

describe('useNeteaseHomeList', () => {
  it('loads the full list with reasons and the dates to look back at', async () => {
    const list = setup()
    await list.start()
    await flushPromises()
    expect(mocks.invoke).toHaveBeenCalledWith('get_netease_home_section', { source: 'daily_recommend', limit: 100 })
    expect(list.ids()).toEqual(['netease:1', 'netease:2'])
    expect(list.content.value.reasons).toEqual({ 'netease:1': 'why' })
    expect(list.dates.value).toEqual(['2026-12-20', '2026-12-18'])
  })

  it('shows what the home page already has while the full list loads', async () => {
    const list = setup('daily_recommend', { songs: [{ id: 'netease:9' } as TrackInfo], playlists: [] })
    const loaded = list.start()
    expect(list.ids()).toEqual(['netease:9'])
    expect([list.loading.value, list.refreshing.value]).toEqual([false, true])
    await loaded
    expect(list.ids()).toEqual(['netease:1', 'netease:2'])
  })

  it.each([
    ['the account changed', (list: ReturnType<typeof setup>) => list.start()],
    ['the page was opened signed out', async (list: ReturnType<typeof setup>) => list.reset()],
  ])('does not show the home page content once %s', async (_reason, before) => {
    const list = setup('daily_recommend', { songs: [{ id: 'netease:9' } as TrackInfo], playlists: [] })
    await before(list)
    const loaded = list.start()
    expect(list.ids()).toEqual([])
    expect(list.loading.value).toBe(true)
    await loaded
    expect(list.ids()).toEqual(['netease:1', 'netease:2'])
  })

  it('switches days, keeps loaded days and only asks for a day once', async () => {
    const list = setup()
    await list.start()
    list.selectDate('2026-12-20')
    expect([list.selectedDate.value, list.shownDate.value]).toEqual(['2026-12-20', TODAY])
    await flushPromises()
    expect([list.shownDate.value, list.ids()]).toEqual(['2026-12-20', ['netease:3']])
    list.selectDate('2026-12-18')
    await flushPromises()
    const requests = mocks.invoke.mock.calls.length
    list.selectDate('2026-12-20')
    expect(list.ids()).toEqual(['netease:3'])
    expect(mocks.invoke.mock.calls.length).toBe(requests)
  })

  it('goes back to the shown day when another one fails', async () => {
    const list = setup()
    await list.start()
    responses['2026-12-20'] = new Error('offline')
    list.selectDate('2026-12-20')
    await flushPromises()
    expect(list.selectedDate.value).toBe(TODAY)
    expect(list.ids()).toEqual(['netease:1', 'netease:2'])
    expect(list.error.value).toBeNull()
    expect(list.failures).toHaveLength(1)
  })

  it('reports the reason only when there is nothing to show, and can retry', async () => {
    responses.today = new Error('offline')
    const list = setup()
    await list.start()
    expect(String(list.error.value)).toContain('offline')
    expect(list.failures).toEqual([])
    responses.today = day(1)
    await list.reload()
    expect(list.error.value).toBeNull()
    expect(list.ids()).toEqual(['netease:1'])
  })

  it('hides the date row without membership instead of failing', async () => {
    responses.dates = { code: 400 }
    const list = setup()
    await list.start()
    await flushPromises()
    expect(list.dates.value).toEqual([])
    expect(list.failures).toEqual([])
  })

  it('ignores responses of the previous account', async () => {
    const list = setup()
    const oldToday = deferred<unknown>()
    const oldDates = deferred<unknown>()
    responses.today = oldToday.promise
    responses.dates = oldDates.promise
    void list.start()
    responses.today = day(7)
    responses.dates = { code: 200, data: { dates: ['2026-12-01'] } }
    await list.start()
    oldToday.resolve(day(8))
    oldDates.resolve({ code: 200, data: { dates: ['2026-11-01'] } })
    await flushPromises()
    expect(list.ids()).toEqual(['netease:7'])
    expect(list.dates.value).toEqual(['2026-12-01'])
  })

  it('reads playlists for playlist sections without asking for dates', async () => {
    responses.today = { code: 200, result: [{ id: 5, name: 'list' }] }
    const list = setup('personalized')
    await list.start()
    expect(list.content.value.playlists.map(playlist => playlist.id)).toEqual(['5'])
    expect(mocks.invoke).toHaveBeenCalledTimes(1)
  })
})
