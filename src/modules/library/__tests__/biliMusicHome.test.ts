import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createInvokeRouter, deferred, flushPromises } from '@/stores/__tests__/storeTestUtils'
import {
  BILI_MUSIC_CACHE_TTL_MS,
  cachedBiliMusicRank,
  clearBiliMusicHomeCache,
  createBiliMusicHome,
  loadBiliMusicHot,
  loadBiliMusicRank,
} from '../biliMusicHome'

const mocks = vi.hoisted(() => ({ router: null as ReturnType<typeof createInvokeRouter> | null }))
vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => mocks.router!.invoke(command, args),
}))

const backendTrack = (bvid: string) => ({
  id: `bilibili:${bvid}`, title: `Song ${bvid}`, artist: '官方账号', album: '', duration_ms: 180_000,
  source: 'bilibili', url: '', cover_url: `https://i0.hdslb.com/${bvid}.jpg`, added_at: 0,
})
const rank = (bvids: string[], periodNumber = 48) => ({
  period: { id: 200 + periodNumber, periodNumber, publishTimeSec: 1_795_000_000 },
  tracks: bvids.map(backendTrack),
})
const ids = (tracks: { id: string }[]) => tracks.map(track => track.id)

describe('Bilibili music home loading', () => {
  let router: ReturnType<typeof createInvokeRouter>

  beforeEach(() => {
    router = createInvokeRouter()
    mocks.router = router
    clearBiliMusicHomeCache()
  })

  afterEach(() => vi.useRealTimers())

  it('maps rank types to list types and keeps non-empty ranks for ten minutes', async () => {
    vi.useFakeTimers({ now: 1_000_000 })
    router.on('get_bili_music_rank', () => rank(['BV1', 'BV2']))

    const loaded = await loadBiliMusicRank('original')
    expect(ids(loaded.tracks)).toEqual(['bilibili:BV1', 'bilibili:BV2'])
    expect(loaded.tracks[0]).toMatchObject({ durationMs: 180_000, coverUrl: 'https://i0.hdslb.com/BV1.jpg' })
    expect(loaded.period).toEqual({ id: 248, periodNumber: 48, publishTimeSec: 1_795_000_000 })
    expect(router.callsOf('get_bili_music_rank').map(call => call.args)).toEqual([{ listType: 2 }])

    await loadBiliMusicRank('original')
    expect(router.callsOf('get_bili_music_rank')).toHaveLength(1)
    expect(cachedBiliMusicRank('hot')).toBeNull()

    vi.setSystemTime(1_000_000 + BILI_MUSIC_CACHE_TTL_MS + 1)
    expect(cachedBiliMusicRank('original')).toBeNull()
    await loadBiliMusicRank('original')
    await loadBiliMusicRank('original', true)
    expect(router.callsOf('get_bili_music_rank')).toHaveLength(3)
  })

  it('does not cache empty results and coalesces concurrent loads', async () => {
    const reply = deferred<unknown>()
    router.on('get_bili_music_hot', () => reply.promise, () => [backendTrack('BV9')])

    const first = loadBiliMusicHot()
    const second = loadBiliMusicHot(true)
    reply.resolve([])
    expect(await first).toEqual([])
    expect(await second).toEqual([])
    expect(router.callsOf('get_bili_music_hot')).toHaveLength(1)

    expect(ids(await loadBiliMusicHot())).toEqual(['bilibili:BV9'])
    expect(router.callsOf('get_bili_music_hot')).toHaveLength(2)
  })

  it('ignores malformed payloads instead of showing broken rows', async () => {
    router.on('get_bili_music_rank', () => ({ period: { id: 0 }, tracks: 'broken' }))
    router.on('get_bili_music_hot', () => null)

    expect(await loadBiliMusicRank('hot')).toEqual({ period: null, tracks: [] })
    expect(await loadBiliMusicHot()).toEqual([])
  })
})

describe('createBiliMusicHome', () => {
  let router: ReturnType<typeof createInvokeRouter>

  beforeEach(() => {
    router = createInvokeRouter()
    mocks.router = router
    clearBiliMusicHomeCache()
  })

  it('loads both sections independently and keeps content when a refresh fails', async () => {
    router.on('get_bili_music_rank', () => rank(['BV1']), () => { throw new Error('412') })
    router.on('get_bili_music_hot', () => { throw new Error('offline') })
    const home = createBiliMusicHome()

    await home.refresh()
    expect(ids(home.state.rank.songs)).toEqual(['bilibili:BV1'])
    expect(home.state.rankPeriod?.periodNumber).toBe(48)
    expect(home.state.hot).toMatchObject({ songs: [], loading: false, error: 'Error: offline' })

    await home.loadRank(true)
    expect(ids(home.state.rank.songs)).toEqual(['bilibili:BV1'])
    expect(home.state.rank).toMatchObject({ loading: false, error: null })
  })

  it('switching rank types clears the previous chart and drops its late reply', async () => {
    const hotReply = deferred<unknown>()
    router.on('get_bili_music_rank', () => hotReply.promise, () => rank(['BV-original'], 12))
    router.on('get_bili_music_hot', () => [])
    const home = createBiliMusicHome()

    const firstLoad = home.refresh()
    await flushPromises()
    expect(home.state.rank.loading).toBe(true)

    home.selectRankType('original')
    expect(home.state.rank.songs).toEqual([])
    await flushPromises()
    expect(ids(home.state.rank.songs)).toEqual(['bilibili:BV-original'])
    expect(home.state.rankPeriod?.periodNumber).toBe(12)

    hotReply.resolve(rank(['BV-hot']))
    await firstLoad
    expect(home.state.rankType).toBe('original')
    expect(ids(home.state.rank.songs)).toEqual(['bilibili:BV-original'])
    expect(router.callsOf('get_bili_music_rank').map(call => call.args)).toEqual([{ listType: 1 }, { listType: 2 }])
  })

  it('switching back to a chart loaded within ten minutes reuses it without a request', async () => {
    router.on('get_bili_music_rank', () => rank(['BV-hot']), () => rank(['BV-original'], 12))
    router.on('get_bili_music_hot', () => [])
    const home = createBiliMusicHome()
    await home.refresh()
    home.selectRankType('original')
    await flushPromises()

    home.selectRankType('hot')
    expect(home.state.rank.loading).toBe(false)
    await flushPromises()
    expect(ids(home.state.rank.songs)).toEqual(['bilibili:BV-hot'])
    expect(router.callsOf('get_bili_music_rank')).toHaveLength(2)
  })

  it('a refresh within ten minutes shows both cached sections at once without requests', async () => {
    router.on('get_bili_music_rank', () => rank(['BV1']))
    router.on('get_bili_music_hot', () => [backendTrack('BV2')])
    const home = createBiliMusicHome()
    await home.refresh()

    const refreshing = home.refresh()
    expect(home.state.rank.loading).toBe(false)
    expect(home.state.hot.loading).toBe(false)
    await refreshing

    expect(ids(home.state.rank.songs)).toEqual(['bilibili:BV1'])
    expect(ids(home.state.hot.songs)).toEqual(['bilibili:BV2'])
    expect(router.callsOf('get_bili_music_rank')).toHaveLength(1)
    expect(router.callsOf('get_bili_music_hot')).toHaveLength(1)
  })

  it('a forced refresh bypasses both caches and shows the new content', async () => {
    router.on('get_bili_music_rank', () => rank(['BV1']), () => rank(['BV3'], 49))
    router.on('get_bili_music_hot', () => [backendTrack('BV2')], () => [backendTrack('BV4')])
    const home = createBiliMusicHome()
    await home.refresh()

    const refreshing = home.refresh(true)
    expect(home.state.rank.loading).toBe(true)
    expect(home.state.hot.loading).toBe(true)
    await refreshing

    expect(ids(home.state.rank.songs)).toEqual(['bilibili:BV3'])
    expect(home.state.rankPeriod?.periodNumber).toBe(49)
    expect(ids(home.state.hot.songs)).toEqual(['bilibili:BV4'])
    expect(home.state.hot.loading).toBe(false)
  })

  it('failures that arrive after reset leave the sections clean', async () => {
    const rankReply = deferred<unknown>()
    const hotReply = deferred<unknown>()
    router.on('get_bili_music_rank', () => rankReply.promise)
    router.on('get_bili_music_hot', () => hotReply.promise)
    const home = createBiliMusicHome()

    const loading = home.refresh()
    await flushPromises()
    expect(home.state.rank.loading).toBe(true)
    expect(home.state.hot.loading).toBe(true)
    home.reset()
    rankReply.reject(new Error('412'))
    hotReply.reject(new Error('offline'))
    await loading

    expect(home.state.rank).toMatchObject({ songs: [], loading: false, error: null })
    expect(home.state.hot).toMatchObject({ songs: [], loading: false, error: null })
  })

  it('reset hides everything and late replies stay hidden', async () => {
    const reply = deferred<unknown>()
    router.on('get_bili_music_rank', () => rank(['BV1']))
    router.on('get_bili_music_hot', () => reply.promise)
    const home = createBiliMusicHome()

    const loading = home.refresh()
    await flushPromises()
    home.reset()
    reply.resolve([backendTrack('BV2')])
    await loading

    expect(home.state.rank).toMatchObject({ songs: [], loading: false, error: null })
    expect(home.state.hot).toMatchObject({ songs: [], loading: false, error: null })
    expect(home.state.rankPeriod).toBeNull()
  })
})
