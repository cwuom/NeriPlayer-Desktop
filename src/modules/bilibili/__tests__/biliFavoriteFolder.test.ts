import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createInvokeRouter } from '@/stores/__tests__/storeTestUtils'
import type { TrackInfo } from '@/types/track'
import {
  cancelBiliDetailLoad,
  BILI_COLLECTION_SNAPSHOT_MAX_AGE_MS,
  loadBiliFavoriteFolder,
  nextBiliDetailLoadId,
  nextFolderSnapshot,
  parseBiliDetailPages,
  resolveBiliFavoriteFolderRefresh,
  reusableFolderSignature,
  type BiliFavoriteFolderContents,
} from '../biliFavoriteFolder'

const mocks = vi.hoisted(() => ({ router: null as ReturnType<typeof createInvokeRouter> | null }))
vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => mocks.router!.invoke(command, args),
}))

describe('loadBiliFavoriteFolder', () => {
  const header = { id: 1001, fid: 10, mid: 42, title: '默认收藏夹', cover: 'https://i0.hdslb.com/c.jpg', media_count: 3, upper: { mid: 42, name: 'UP' } }
  const backendTrack = (bvid: string) => ({
    id: `bilibili:${bvid}`, title: bvid, artist: 'UP', album: '', duration_ms: 61_000,
    source: 'bilibili', url: '', cover_url: `https://i0.hdslb.com/${bvid}.jpg`, added_at: 0,
  })
  const folder = (overrides: Record<string, unknown> = {}) => ({
    info: header, signature: '3#sig', unchanged: false, tracks: [backendTrack('BV1'), backendTrack('BV5')],
    missingPages: 0, capped: false, ...overrides,
  })

  beforeEach(() => { mocks.router = createInvokeRouter() })

  it('loads the whole folder in one request and reads the header from its info', async () => {
    const router = mocks.router!
    router.on('get_bili_favorite_folder', () => folder())

    const loaded = await loadBiliFavoriteFolder(1001, 7, () => true, 'cached-sig')

    expect(router.callsOf('get_bili_favorite_folder').map(call => call.args)).toEqual([
      { mediaId: 1001, cachedSignature: 'cached-sig', loadId: 7 },
    ])
    expect(router.callsOf('get_bili_fav_folder_info')).toEqual([])
    expect(loaded).toMatchObject({ info: header, signature: '3#sig', unchanged: false, missingPages: 0, capped: false, hasCollections: false })
    // 后端 TrackInfo 是 snake_case，要规整成前端字段
    expect(loaded!.tracks.map(track => [track.id, track.durationMs, track.coverUrl])).toEqual([
      ['bilibili:BV1', 61_000, 'https://i0.hdslb.com/BV1.jpg'],
      ['bilibili:BV5', 61_000, 'https://i0.hdslb.com/BV5.jpg'],
    ])
  })

  it('sends no signature without a cache and never reports unchanged then', async () => {
    const router = mocks.router!
    router.on('get_bili_favorite_folder', () => folder({ unchanged: true, tracks: [] }))

    const loaded = await loadBiliFavoriteFolder(1001, 7, () => true)

    expect(router.callsOf('get_bili_favorite_folder')[0].args).toEqual({ mediaId: 1001, cachedSignature: null, loadId: 7 })
    expect(loaded?.unchanged).toBe(false)
  })

  it('falls back to folder info when the first page lacks the owner', async () => {
    const router = mocks.router!
    router.on('get_bili_favorite_folder', () => folder({ info: { id: 1001, title: '默认收藏夹' } }))
    router.on('get_bili_fav_folder_info', () => ({ data: header }))

    const loaded = await loadBiliFavoriteFolder(1001, 7, () => true)

    expect(router.callsOf('get_bili_fav_folder_info').map(call => call.args)).toEqual([{ mediaId: 1001 }])
    expect(loaded?.info).toEqual(header)
  })

  it('drops the result once superseded', async () => {
    const router = mocks.router!
    let current = true
    router.on('get_bili_favorite_folder', () => { current = false; return folder({ info: {} }) })

    expect(await loadBiliFavoriteFolder(1001, 7, () => current)).toBeNull()
    expect(router.callsOf('get_bili_fav_folder_info')).toEqual([])
  })

  it('drops the result when superseded while the folder info fallback is in flight', async () => {
    const router = mocks.router!
    let current = true
    router.on('get_bili_favorite_folder', () => folder({ info: {} }))
    router.on('get_bili_fav_folder_info', () => { current = false; return { data: header } })

    expect(await loadBiliFavoriteFolder(1001, 7, () => current)).toBeNull()
    expect(router.callsOf('get_bili_fav_folder_info')).toHaveLength(1)
  })

  it('tolerates a fallback without data and a malformed payload', async () => {
    const router = mocks.router!
    router.on('get_bili_favorite_folder', () => ({
      info: null, signature: 3, unchanged: 'yes', tracks: 'broken', missingPages: 'many', capped: 1, hasCollections: 'yes',
    }))
    router.on('get_bili_fav_folder_info', () => ({ code: -404 }))

    expect(await loadBiliFavoriteFolder(1001, 7, () => true, 'cached-sig')).toEqual({
      info: {}, signature: '', unchanged: false, tracks: [], missingPages: 0, capped: false, hasCollections: false,
    })
  })

  it('reports whether the full load expanded favorited collections', async () => {
    mocks.router!.on('get_bili_favorite_folder', () => folder({ hasCollections: true }))

    expect((await loadBiliFavoriteFolder(1001, 7, () => true))?.hasCollections).toBe(true)
  })
})

describe('favorite folder snapshot', () => {
  const now = 10 * BILI_COLLECTION_SNAPSHOT_MAX_AGE_MS

  it('reuses the signature of a folder without collections regardless of age', () => {
    expect(reusableFolderSignature({ latestPageSignature: 'sig' }, now)).toBe('sig')
    expect(reusableFolderSignature({ collectionsExpandedAt: now }, now)).toBeUndefined()
    expect(reusableFolderSignature(null, now)).toBeUndefined()
  })

  it('stops reusing an expanded collection snapshot once it expires', () => {
    const snapshot = (age: number) => ({ latestPageSignature: 'sig', collectionsExpandedAt: now - age })
    expect(reusableFolderSignature(snapshot(BILI_COLLECTION_SNAPSHOT_MAX_AGE_MS - 1), now)).toBe('sig')
    expect(reusableFolderSignature(snapshot(BILI_COLLECTION_SNAPSHOT_MAX_AGE_MS), now)).toBeUndefined()
    // 系统时间被往回调时快照时间不可信，也整夹重拉
    expect(reusableFolderSignature(snapshot(-1), now)).toBeUndefined()
  })

  it('keeps the original expansion time when the cache is reused so rewriting does not renew it', () => {
    const cached = { latestPageSignature: 'sig', collectionsExpandedAt: now - 1000 }
    expect(nextFolderSnapshot({ signature: 'sig', unchanged: true, hasCollections: false }, cached, now))
      .toEqual({ latestPageSignature: 'sig', collectionsExpandedAt: now - 1000 })
    expect(nextFolderSnapshot({ signature: 'new', unchanged: false, hasCollections: true }, cached, now))
      .toEqual({ latestPageSignature: 'new', collectionsExpandedAt: now })
    expect(nextFolderSnapshot({ signature: 'new', unchanged: false, hasCollections: false }, cached, now))
      .toEqual({ latestPageSignature: 'new', collectionsExpandedAt: undefined })
  })
})

describe('parseBiliDetailPages', () => {
  it('normalizes backend tracks and keeps the completeness flags', () => {
    const parsed = parseBiliDetailPages({
      tracks: [{ id: 'bilibili:BV1', title: 'BV1', artist: 'UP', album: '', duration_ms: 61_000, source: 'bilibili', url: '', cover_url: '' }],
      missingPages: 2,
      capped: true,
    })

    expect(parsed.tracks.map(track => [track.id, track.durationMs])).toEqual([['bilibili:BV1', 61_000]])
    expect(parsed).toMatchObject({ missingPages: 2, capped: true })
  })

  it('reads missing or malformed fields as an empty, complete list', () => {
    expect(parseBiliDetailPages({})).toEqual({ tracks: [], missingPages: 0, capped: false })
    expect(parseBiliDetailPages({ tracks: {}, missingPages: Number.NaN, capped: 'true' }))
      .toEqual({ tracks: [], missingPages: 0, capped: false })
  })
})

describe('bili detail load tokens', () => {
  beforeEach(() => { mocks.router = createInvokeRouter() })

  it('never repeats a token, even across a page reload', () => {
    const now = Date.now()
    const first = nextBiliDetailLoadId()
    const second = nextBiliDetailLoadId()

    expect(first).toBeGreaterThanOrEqual(now)
    expect(second).toBeGreaterThan(first)
  })

  it('asks the backend to stop that load and ignores a failed request', async () => {
    const router = mocks.router!
    router.on('cancel_bili_detail_load', () => { throw new Error('ipc closed') })

    cancelBiliDetailLoad(42)
    await Promise.resolve()

    expect(router.callsOf('cancel_bili_detail_load').map(call => call.args)).toEqual([{ loadId: 42 }])
  })
})

describe('resolveBiliFavoriteFolderRefresh', () => {
  const track = (id: number): TrackInfo => ({
    id: `bilibili:BV${id}`, title: `video ${id}`, artist: 'uploader', album: '', durationMs: 0, coverUrl: '', audioUrl: '',
  })
  const cached = [track(1), track(2), track(3)]
  const partial = [track(1)]
  const loaded = (overrides: Partial<BiliFavoriteFolderContents> = {}): BiliFavoriteFolderContents => ({
    info: {}, signature: 'sig', unchanged: false, tracks: partial, missingPages: 0, capped: false, hasCollections: false, ...overrides,
  })

  it('reuses the cached list when the first page signature matches and rewrites it to keep the cache fresh', () => {
    expect(resolveBiliFavoriteFolderRefresh(loaded({ unchanged: true, tracks: [] }), cached)).toEqual({
      tracks: cached, incomplete: false, complete: true, writeCache: true,
    })
  })

  it('a complete fetch replaces the cached favorites', () => {
    expect(resolveBiliFavoriteFolderRefresh(loaded(), cached)).toEqual({
      tracks: partial, incomplete: false, complete: true, writeCache: true,
    })
  })

  it('a fetch with missing pages keeps showing the previous cache', () => {
    expect(resolveBiliFavoriteFolderRefresh(loaded({ missingPages: 2 }), cached)).toEqual({
      tracks: cached, incomplete: true, complete: false, writeCache: false,
    })
  })

  it('a fetch with missing pages and no cache shows the partial result as incomplete', () => {
    expect(resolveBiliFavoriteFolderRefresh(loaded({ missingPages: 1 }), null)).toEqual({
      tracks: partial, incomplete: true, complete: false, writeCache: false,
    })
  })

  it('a list cut at the page cap is shown but neither cached nor synced', () => {
    expect(resolveBiliFavoriteFolderRefresh(loaded({ capped: true }), cached)).toEqual({
      tracks: partial, incomplete: false, complete: false, writeCache: false,
    })
  })
})
