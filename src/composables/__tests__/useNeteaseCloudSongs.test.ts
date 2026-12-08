import { effectScope } from 'vue'
import { describe, expect, it, vi } from 'vitest'
import { deferred, flushPromises } from '@/stores/__tests__/storeTestUtils'
import type { NeteaseCloudPage } from '@/modules/netease/cloudSongs'
import { onNeteaseAccountChanged, useNeteaseCloudSongs } from '../useNeteaseCloudSongs'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('@/stores/auth', () => ({ AUTH_CHANGED_EVENT: 'neri:auth-changed' }))

function page(ids: number[], patch: Partial<NeteaseCloudPage> = {}): NeteaseCloudPage {
  return {
    songs: ids.map(id => ({ id, name: `song-${id}`, artist: '', album: '', albumId: 0, durationMs: 0, coverUrl: null })),
    consumed: ids.length,
    totalCount: ids.length,
    usedBytes: 1024,
    maxBytes: 4096,
    hasMore: false,
    fingerprint: `page-${ids.join(',')}`,
    ...patch,
  }
}

function setup(fetchPage: (offset: number) => Promise<NeteaseCloudPage>) {
  const scope = effectScope()
  const cloud = scope.run(() => useNeteaseCloudSongs(fetchPage))!
  return { scope, cloud }
}

describe('useNeteaseCloudSongs', () => {
  it('loads every page and reports the capacity', async () => {
    const pages = [page([1], { hasMore: true, totalCount: 2 }), page([2], { totalCount: 2 })]
    const { cloud } = setup(async () => pages.shift()!)

    const loading = cloud.reload()
    expect(cloud.loading.value).toBe(true)
    await loading

    expect(cloud.tracks.value.map(track => track.id)).toEqual(['netease:1', 'netease:2'])
    expect([cloud.totalCount.value, cloud.usedBytes.value, cloud.maxBytes.value]).toEqual([2, 1024, 4096])
    expect([cloud.loading.value, cloud.loadingMore.value, cloud.incomplete.value]).toEqual([false, false, false])
  })

  it('switches to the sign-in state when the backend reports an expired session', async () => {
    const pages = [page([1])]
    const responses: Array<() => Promise<NeteaseCloudPage>> = [
      async () => pages[0],
      async () => { throw 'API error: NETEASE_CLOUD_LOGIN_REQUIRED' },
    ]
    const { cloud } = setup(() => responses.shift()!())
    await cloud.reload()
    await cloud.reload()

    expect(cloud.loginRequired.value).toBe(true)
    expect(cloud.tracks.value).toEqual([])
    expect(cloud.error.value).toBeNull()
  })

  it('keeps the loaded prefix when a later page fails and reports the error when nothing loaded', async () => {
    const responses: Array<() => Promise<NeteaseCloudPage>> = [
      async () => page([1], { hasMore: true, totalCount: 5 }),
      async () => { throw new Error('network down') },
      async () => { throw new Error('busy') },
    ]
    const { cloud } = setup(() => responses.shift()!())
    await cloud.reload()

    expect(cloud.tracks.value).toHaveLength(1)
    expect(cloud.failed.value).toBe(true)
    expect(cloud.incomplete.value).toBe(true)
    expect(cloud.loadingMore.value).toBe(false)

    cloud.stop()
    await cloud.reload()
    expect(cloud.error.value).toBe('Error: busy')
    expect(cloud.failed.value).toBe(false)
  })

  it('refreshes in place and ignores the superseded load', async () => {
    const stale = deferred<NeteaseCloudPage>()
    const responses: Array<() => Promise<NeteaseCloudPage>> = [
      async () => page([1]),
      () => stale.promise,
      async () => page([3]),
    ]
    const { cloud } = setup(() => responses.shift()!())
    await cloud.reload()

    const superseded = cloud.reload()
    expect([cloud.loading.value, cloud.refreshing.value]).toEqual([false, true])
    await cloud.reload()
    stale.resolve(page([2]))
    await superseded
    await flushPromises()

    expect(cloud.tracks.value.map(track => track.id)).toEqual(['netease:3'])
    expect(cloud.refreshing.value).toBe(false)
  })

  it('releases the list and drops late pages once the page is left', async () => {
    const late = deferred<NeteaseCloudPage>()
    const { scope, cloud } = setup(() => late.promise)
    const loading = cloud.reload()
    scope.stop()
    late.resolve(page([1]))
    await loading

    expect(cloud.tracks.value).toEqual([])
    expect(cloud.loading.value).toBe(false)
  })

  it('drops the previous account list at once and ignores its late pages after an account switch', async () => {
    const lateA = deferred<NeteaseCloudPage>()
    const pageB = deferred<NeteaseCloudPage>()
    const responses = [async () => page([1]), () => lateA.promise, () => pageB.promise]
    const { cloud } = setup(() => responses.shift()!())
    await cloud.reload()
    const refreshingA = cloud.reload()

    const switching = cloud.switchAccount()
    expect(cloud.tracks.value).toEqual([])
    expect(cloud.loading.value).toBe(true)
    lateA.resolve(page([2]))
    await refreshingA
    expect(cloud.tracks.value).toEqual([])

    pageB.resolve(page([3]))
    await switching
    expect(cloud.tracks.value.map(track => track.id)).toEqual(['netease:3'])
  })
})

describe('onNeteaseAccountChanged', () => {
  const changed = (target: EventTarget, platform: unknown, accountChanged?: boolean) =>
    target.dispatchEvent(new CustomEvent('neri:auth-changed', { detail: { platform, accountChanged } }))

  it('only reacts to NetEase account switches while its scope is alive', () => {
    const target = new EventTarget()
    const scope = effectScope()
    let switches = 0
    scope.run(() => onNeteaseAccountChanged(() => { switches++ }, target))

    changed(target, 'bilibili')
    changed(target, 'netease', false)
    changed(target, 'netease')
    changed(target, 'netease', true)
    expect(switches).toBe(2)

    scope.stop()
    changed(target, 'netease')
    expect(switches).toBe(2)
  })
})
