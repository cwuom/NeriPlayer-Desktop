import { beforeEach, describe, expect, it, vi } from 'vitest'
import { deferred, flushPromises } from '@/stores/__tests__/storeTestUtils'
import type { ServerAlbum, ServerBrowseRequest, ServerPage, ServerProfile } from '../types'

const mocks = vi.hoisted(() => ({
  browse: null as unknown as (profileId: string, request: ServerBrowseRequest) => Promise<ServerPage>,
  requests: [] as ServerBrowseRequest[],
  stored: new Map<string, unknown>(),
}))
vi.mock('../api', () => ({
  browseServer: (profileId: string, request: ServerBrowseRequest) => {
    mocks.requests.push(request)
    return mocks.browse(profileId, request)
  },
}))
vi.mock('@/modules/persistence/persistentCache', () => ({
  getCachedValue: async (_bucket: string, key: string) => mocks.stored.get(key) ?? null,
  setCachedValue: async (_bucket: string, key: string, value: unknown) => { mocks.stored.set(key, value) },
}))

const {
  cachedServerCatalog, cachedServerPage, clearServerSnapshots, loadServerCatalog, loadServerPage, retainServerSnapshots,
} = await import('../browseCache')

const profile: ServerProfile = {
  id: '11111111-1111-4111-8111-111111111111', label: 'NAS', baseUrl: 'https://music.test/', username: 'u', enabled: true, revision: 1,
}
const album = (id: string): ServerAlbum => ({ profileId: profile.id, id, name: id, artist: '', coverUrl: null, songCount: 1, playlist: false })
const page = (ids: string[], hasMore = false): ServerPage => ({ albums: ids.map(album), artists: [], songs: [], hasMore })
const ids = (result: ServerPage | null) => result?.albums.map(item => item.id)

describe('server browse cache', () => {
  beforeEach(() => {
    vi.useRealTimers()
    mocks.requests = []
    mocks.stored.clear()
    clearServerSnapshots()
    retainServerSnapshots([profile])
  })

  it('walks every catalog page, reports progress and stores the complete list', async () => {
    const pages = [page(['a', 'b'], true), page(['b', 'c'], true), page(['d'])]
    mocks.browse = async () => pages.shift()!
    const progress: unknown[] = []

    const result = await loadServerCatalog(profile, 'albums', { onProgress: partial => progress.push(ids(partial)) })

    expect(ids(result)).toEqual(['a', 'b', 'c', 'd'])
    expect(progress).toEqual([['a', 'b'], ['a', 'b', 'c']])
    // 偏移按服务器返回的行数推进，去重后变短也不能漏掉后面的
    expect(mocks.requests.map(request => 'offset' in request && request.offset)).toEqual([0, 2, 4])
    expect([...mocks.stored.keys()]).toEqual([`${profile.id}:1:catalog:albums`])
  })

  it('stops when the server ignores the offset instead of requesting forever', async () => {
    mocks.browse = async () => page(['a', 'b'], true)
    await expect(loadServerCatalog(profile, 'albums')).rejects.toThrow('subsonic:response')
    expect(mocks.requests).toHaveLength(2)
    expect(mocks.stored.size).toBe(0)
  })

  it('serves fresh snapshots without a request and asks again once stale or forced', async () => {
    vi.useFakeTimers({ now: 1_000_000 })
    mocks.browse = async () => page(['a'])
    await loadServerCatalog(profile, 'albums')
    await loadServerCatalog(profile, 'albums')
    expect(mocks.requests).toHaveLength(1)

    await loadServerCatalog(profile, 'albums', { force: true })
    expect(mocks.requests).toHaveLength(2)

    vi.setSystemTime(1_000_000 + 25 * 60 * 60_000)
    await loadServerCatalog(profile, 'albums')
    expect(mocks.requests).toHaveLength(3)

    // 系统时间往回拨过：不能一直当作新鲜
    vi.setSystemTime(10)
    await loadServerCatalog(profile, 'albums')
    expect(mocks.requests).toHaveLength(4)
  })

  it('reads the stored snapshot after a restart so browsing works offline', async () => {
    mocks.browse = async () => page(['a'])
    await loadServerCatalog(profile, 'albums')
    clearServerSnapshots()
    mocks.browse = async () => { throw new Error('API error: subsonic:network') }

    expect(ids(await cachedServerCatalog(profile, 'albums'))).toEqual(['a'])
    await expect(loadServerCatalog(profile, 'albums', { force: true })).rejects.toThrow('network')
    expect(ids(await cachedServerCatalog(profile, 'albums'))).toEqual(['a'])
  })

  it('shares one request between simultaneous callers', async () => {
    const pending = deferred<ServerPage>()
    mocks.browse = () => pending.promise
    const first = loadServerCatalog(profile, 'albums')
    const second = loadServerCatalog(profile, 'albums')
    await flushPromises()
    pending.resolve(page(['a']))
    expect(ids(await first)).toEqual(['a'])
    expect(ids(await second)).toEqual(['a'])
    expect(mocks.requests).toHaveLength(1)
  })

  it('drops results that arrive after the account was removed or changed', async () => {
    const pending = deferred<ServerPage>()
    mocks.browse = () => pending.promise
    const loading = loadServerCatalog(profile, 'albums')
    await flushPromises()
    retainServerSnapshots([{ ...profile, revision: 2 }])
    pending.resolve(page(['old']))
    await loading

    expect(mocks.stored.size).toBe(0)
    expect(await cachedServerCatalog({ ...profile, revision: 2 }, 'albums')).toBeNull()
  })

  it('does not bring a catalog back after the user cleared the cache', async () => {
    mocks.browse = async () => page(['old'])
    await loadServerCatalog(profile, 'albums')
    const pending = deferred<ServerPage>()
    mocks.browse = () => pending.promise
    const loading = loadServerCatalog(profile, 'albums', { force: true })
    await flushPromises()

    mocks.stored.clear()
    clearServerSnapshots()
    pending.resolve(page(['late']))

    expect(ids(await loading)).toEqual(['late'])
    expect(mocks.stored.size).toBe(0)
    expect(await cachedServerCatalog(profile, 'albums')).toBeNull()
  })

  it('keeps search pages out of the database but stores details', async () => {
    mocks.browse = async () => page(['a'])
    await loadServerPage(profile, { kind: 'searchAlbums', query: 'x', offset: 0, size: 30 })
    await loadServerPage(profile, { kind: 'random', size: 30 })
    expect(mocks.stored.size).toBe(0)

    expect(await cachedServerPage(profile, { kind: 'album', id: 'a' })).toBeNull()
    await loadServerPage(profile, { kind: 'album', id: 'a' })
    expect(mocks.stored.size).toBe(1)
    clearServerSnapshots()
    expect(ids(await cachedServerPage(profile, { kind: 'album', id: 'a' }))).toEqual(['a'])
  })
})
