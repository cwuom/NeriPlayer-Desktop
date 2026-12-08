import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createInvokeRouter } from '@/stores/__tests__/storeTestUtils'
import type { TrackInfo } from '@/types/track'
import { removeCachedValue } from '@/modules/persistence/persistentCache'
import { getCachedPlaylistDetail, playlistDetailCacheKey, saveCachedPlaylistDetail } from '@/modules/library/playlistDetailCache'
import {
  BILI_WATCH_LATER_ACCOUNT_CHANGED,
  biliWatchLaterRoute,
  getBiliAccountMid,
  isBiliWatchLaterAccountChanged,
  loadBiliWatchLater,
} from '../biliWatchLater'

const mocks = vi.hoisted(() => ({ router: null as ReturnType<typeof createInvokeRouter> | null }))
vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => mocks.router!.invoke(command, args),
}))

const ACCOUNT = 7
const cacheKey = playlistDetailCacheKey('bilibili-watch-later', ACCOUNT)

const backendTrack = (aid: number) => ({
  id: `bilibili:BV${aid}`, title: `Video ${aid}`, artist: 'Up', album: '', duration_ms: 60_000,
  source: 'bilibili', url: '', cover_url: `https://i0.hdslb.com/${aid}.jpg`, added_at: 0,
})
const cachedTrack = (aid: number): TrackInfo => ({
  id: `bilibili:BV${aid}`, title: 'Cached', artist: 'Uploader', album: '', durationMs: 60_000,
  coverUrl: `https://i0.hdslb.com/${aid}.jpg`, audioUrl: '', source: 'bilibili',
})
const ids = (tracks: TrackInfo[]) => tracks.map(track => track.id)
const watchLater = (aids: number[], overrides: Record<string, unknown> = {}) => ({
  tracks: aids.map(backendTrack), missingPages: 0, capped: false, ...overrides,
})

async function cachedIds() {
  const cached = await getCachedPlaylistDetail(cacheKey)
  return cached ? ids(cached.tracks) : null
}

describe('loadBiliWatchLater', () => {
  let router: ReturnType<typeof createInvokeRouter>
  let shown: string[][]
  const load = (isCurrent = () => true) => loadBiliWatchLater(ACCOUNT, 9, isCurrent, tracks => shown.push(ids(tracks)))

  beforeEach(async () => {
    router = createInvokeRouter()
    mocks.router = router
    shown = []
    await removeCachedValue('platform_detail', cacheKey)
  })

  it('shows the account cache first, then loads the list and caches it for that account', async () => {
    await saveCachedPlaylistDetail(cacheKey, { tracks: [cachedTrack(90)] })
    router.on('get_bili_account_mid', () => ACCOUNT)
    router.on('get_bili_watch_later', () => watchLater([1, 2]))

    const loaded = await load()

    expect(shown).toEqual([['bilibili:BV90']])
    expect(router.callsOf('get_bili_watch_later').map(call => call.args)).toEqual([{ expectedMid: ACCOUNT, loadId: 9 }])
    expect(ids(loaded!.tracks)).toEqual(['bilibili:BV1', 'bilibili:BV2'])
    // 后端 TrackInfo 是 snake_case，要规整成前端字段
    expect(loaded!.tracks[0]).toMatchObject({ durationMs: 60_000, coverUrl: 'https://i0.hdslb.com/1.jpg' })
    expect(loaded!.incomplete).toBe(false)
    expect(await cachedIds()).toEqual(['bilibili:BV1', 'bilibili:BV2'])
  })

  it('rejects a previous account entry before showing its cache or requesting', async () => {
    await saveCachedPlaylistDetail(cacheKey, { tracks: [cachedTrack(90)] })
    for (const activeMid of [8, null]) {
      router.set('get_bili_account_mid', () => activeMid)

      const error = await load().catch(reason => reason)

      expect(isBiliWatchLaterAccountChanged(error)).toBe(true)
    }
    expect(shown).toEqual([])
    expect(router.callsOf('get_bili_watch_later')).toEqual([])
    expect(await cachedIds()).toEqual(['bilibili:BV90'])
  })

  it('does not cache the result of an account switch during the request under the previous account', async () => {
    await saveCachedPlaylistDetail(cacheKey, { tracks: [cachedTrack(90)] })
    router.on('get_bili_account_mid', () => ACCOUNT)
    router.on('get_bili_watch_later', () => { throw `API error: ${BILI_WATCH_LATER_ACCOUNT_CHANGED}` })

    const error = await load().catch(reason => reason)

    expect(isBiliWatchLaterAccountChanged(error)).toBe(true)
    expect(await cachedIds()).toEqual(['bilibili:BV90'])
  })

  it('keeps the previous cache and reports an incomplete list when a page is missing', async () => {
    await saveCachedPlaylistDetail(cacheKey, { tracks: [cachedTrack(90)] })
    router.on('get_bili_account_mid', () => ACCOUNT)
    router.on('get_bili_watch_later', () => watchLater([1], { missingPages: 1 }))

    const loaded = await load()

    expect(ids(loaded!.tracks)).toEqual(['bilibili:BV90'])
    expect(loaded!.incomplete).toBe(true)
    expect(await cachedIds()).toEqual(['bilibili:BV90'])
  })

  it('shows the partial list without a cache but never caches it', async () => {
    router.on('get_bili_account_mid', () => ACCOUNT)
    router.on('get_bili_watch_later', () => watchLater([1], { missingPages: 1 }))

    const loaded = await load()

    expect(ids(loaded!.tracks)).toEqual(['bilibili:BV1'])
    expect(loaded!.incomplete).toBe(true)
    expect(await cachedIds()).toBeNull()
  })

  it('does not cache a list cut off by the page cap', async () => {
    router.on('get_bili_account_mid', () => ACCOUNT)
    router.on('get_bili_watch_later', () => watchLater([1], { capped: true }))

    const loaded = await load()

    expect(ids(loaded!.tracks)).toEqual(['bilibili:BV1'])
    expect(loaded!.incomplete).toBe(false)
    expect(await cachedIds()).toBeNull()
  })

  it('drops the old cache once the list has been emptied', async () => {
    await saveCachedPlaylistDetail(cacheKey, { tracks: [cachedTrack(90)] })
    router.on('get_bili_account_mid', () => ACCOUNT)
    router.on('get_bili_watch_later', () => watchLater([]))

    const loaded = await load()

    expect(loaded!.tracks).toEqual([])
    expect(await cachedIds()).toBeNull()
  })

  it('gives up without requesting once the page has moved on', async () => {
    let current = true
    router.on('get_bili_account_mid', () => { current = false; return ACCOUNT })

    await expect(loadBiliWatchLater(ACCOUNT, 9, () => current, () => {})).resolves.toBeNull()
    expect(router.callsOf('get_bili_watch_later')).toEqual([])
  })

  it('gives up before showing the cache when the page moves on while reading it', async () => {
    await saveCachedPlaylistDetail(cacheKey, { tracks: [cachedTrack(90)] })
    let checks = 0
    router.on('get_bili_account_mid', () => ACCOUNT)

    // 第 1 次核对在拿到账号后，第 2 次在读完缓存后
    await expect(load(() => ++checks < 2)).resolves.toBeNull()
    expect(shown).toEqual([])
    expect(router.callsOf('get_bili_watch_later')).toEqual([])
  })

  it('drops a reply that arrives after the page moved on and leaves the cache alone', async () => {
    await saveCachedPlaylistDetail(cacheKey, { tracks: [cachedTrack(90)] })
    let current = true
    router.on('get_bili_account_mid', () => ACCOUNT)
    router.on('get_bili_watch_later', () => { current = false; return watchLater([1, 2]) })

    await expect(load(() => current)).resolves.toBeNull()
    expect(shown).toEqual([['bilibili:BV90']])
    expect(await cachedIds()).toEqual(['bilibili:BV90'])
  })
})

describe('bili watch later helpers', () => {
  beforeEach(() => { mocks.router = createInvokeRouter() })

  it('only accepts a positive account mid', async () => {
    for (const [raw, expected] of [[7, 7], [0, null], [null, null], ['7', null], [-1, null]] as const) {
      mocks.router!.set('get_bili_account_mid', () => raw)
      await expect(getBiliAccountMid()).resolves.toBe(expected)
    }
  })

  it('opens the playlist page keyed by the account mid', () => {
    expect(biliWatchLaterRoute(7)).toEqual({
      name: 'bili-playlist', params: { mediaId: '7' }, query: { kind: 'watch_later' },
    })
  })
})
