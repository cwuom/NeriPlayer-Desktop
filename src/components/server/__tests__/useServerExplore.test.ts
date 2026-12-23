import { effectScope, nextTick, reactive } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { deferred, flushPromises, type Deferred } from '@/stores/__tests__/storeTestUtils'
import type { ServerAlbum, ServerBrowseRequest, ServerPage, ServerProfile } from '@/modules/server/types'
import type { ServerExploreContext } from '../useServerExplore'

interface Call { id: string, request: ServerBrowseRequest, force: boolean, reply: Deferred<ServerPage> }
const mocks = vi.hoisted(() => ({ calls: [] as Call[] }))
vi.mock('@/modules/server/browseCache', () => ({
  emptyServerPage: () => ({ albums: [], artists: [], songs: [], hasMore: false }),
  serverPageSize: (page: ServerPage) => page.albums.length + page.artists.length + page.songs.length,
  loadServerPage: (profile: ServerProfile, request: ServerBrowseRequest, options?: { force?: boolean }) => {
    const reply = deferred<ServerPage>()
    mocks.calls.push({ id: profile.id, request, force: !!options?.force, reply })
    return reply.promise
  },
}))
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }) }))

const { useServerExplore } = await import('../useServerExplore')

const profile = (id: string): ServerProfile => ({ id, label: id, baseUrl: 'https://music.test/', username: 'u', enabled: true, revision: 1 })
const album = (id: string): ServerAlbum => ({ profileId: 'a', id, name: id, artist: '', coverUrl: null, songCount: 1, playlist: false })
const page = (ids: string[], hasMore = false): ServerPage => ({ albums: ids.map(album), artists: [], songs: [], hasMore })

describe('useServerExplore', () => {
  let scope: ReturnType<typeof effectScope>
  let context: ServerExploreContext

  beforeEach(() => {
    vi.useFakeTimers()
    mocks.calls = []
    scope = effectScope()
    context = reactive<ServerExploreContext>({
      query: '', kind: 'songs', discovery: 'newest', profiles: [profile('a')], selectedId: null, active: true,
    })
  })
  afterEach(() => {
    scope.stop()
    vi.useRealTimers()
  })

  const start = () => scope.run(() => useServerExplore(() => ({ ...context, profiles: [...context.profiles] })))!
  const settle = async () => { await nextTick(); await flushPromises() }

  it('appends pages and stops when a server keeps returning the same rows', async () => {
    const explore = start()
    mocks.calls[0].reply.resolve(page(['1', '2'], true))
    await settle()
    explore.loadMore('a')
    explore.loadMore('a')
    expect(mocks.calls).toHaveLength(2)
    expect(mocks.calls[1].request).toEqual({ kind: 'albums', order: 'newest', offset: 2, size: 30 })
    mocks.calls[1].reply.resolve(page(['1', '2'], true))
    await settle()
    expect(explore.sections.value[0].page.albums).toHaveLength(2)
    expect(explore.sections.value[0].page.hasMore).toBe(false)
    explore.loadMore('a')
    expect(mocks.calls).toHaveLength(2)
  })

  it('shows one server while another fails, and retries exactly the page that failed', async () => {
    context.profiles = [profile('a'), profile('b')]
    const explore = start()
    mocks.calls[0].reply.reject(new Error('API error: subsonic:timeout'))
    mocks.calls[1].reply.resolve(page(['1'], true))
    await settle()
    expect(explore.sections.value.map(section => [!!section.error, section.loaded])).toEqual([[true, false], [false, true]])

    explore.loadMore('b')
    mocks.calls[2].reply.reject(new Error('API error: subsonic:network'))
    await settle()
    expect(explore.sections.value[1]).toMatchObject({ more: true, loading: false })
    explore.retry('b')
    expect(mocks.calls[3].request).toMatchObject({ offset: 1 })
    explore.retry('a')
    expect(mocks.calls[4].request).toMatchObject({ offset: 0 })
  })

  it('waits for typing to pause and discards answers to an earlier query', async () => {
    const explore = start()
    const stale = mocks.calls[0]
    context.query = 'mo'
    await settle()
    context.query = 'moon'
    await settle()
    expect(mocks.calls).toHaveLength(1)
    vi.advanceTimersByTime(300)
    await settle()
    expect(mocks.calls[1].request).toEqual({ kind: 'songs', query: 'moon', offset: 0, size: 30 })

    stale.reply.resolve(page(['old']))
    await settle()
    expect(explore.sections.value[0].page.albums).toEqual([])
    expect(explore.sections.value[0].loading).toBe(true)

    // 换分类不用等
    context.kind = 'albums'
    await settle()
    expect(mocks.calls[2].request).toMatchObject({ kind: 'searchAlbums', query: 'moon' })
  })

  it('runs at most three requests at once and never starts the ones that were cancelled', async () => {
    context.profiles = ['a', 'b', 'c', 'd', 'e'].map(profile)
    start()
    await settle()
    expect(mocks.calls.map(call => call.id)).toEqual(['a', 'b', 'c'])
    mocks.calls[0].reply.resolve(page([]))
    await settle()
    expect(mocks.calls.map(call => call.id)).toEqual(['a', 'b', 'c', 'd'])

    context.active = false
    await settle()
    for (const call of mocks.calls) call.reply.resolve(page([]))
    await settle()
    expect(mocks.calls).toHaveLength(4)
  })

  it('does nothing in the background and loads what is missing on return', async () => {
    context.active = false
    const explore = start()
    expect(mocks.calls).toHaveLength(0)
    context.active = true
    await settle()
    mocks.calls[0].reply.resolve(page(['1']))
    await settle()

    context.active = false
    await settle()
    context.active = true
    await settle()
    expect(mocks.calls).toHaveLength(1)

    explore.refreshAll()
    expect(mocks.calls[1].force).toBe(true)
    expect(explore.sections.value[0].page.albums).toHaveLength(1)
  })

  it('asks only the selected server', async () => {
    context.profiles = [profile('a'), profile('b')]
    context.selectedId = 'b'
    context.discovery = 'random'
    const explore = start()
    expect(mocks.calls.map(call => [call.id, call.request])).toEqual([['b', { kind: 'random', size: 30 }]])
    expect(explore.visibleSections.value.map(section => section.profile.id)).toEqual(['b'])
  })
})
