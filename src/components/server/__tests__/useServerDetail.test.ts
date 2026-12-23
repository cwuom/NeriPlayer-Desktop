import { effectScope, nextTick, reactive } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { deferred, flushPromises, type Deferred } from '@/stores/__tests__/storeTestUtils'
import type { ServerBrowseRequest, ServerPage, ServerProfile } from '@/modules/server/types'

interface Call { request: ServerBrowseRequest, force: boolean, reply: Deferred<ServerPage> }
const mocks = vi.hoisted(() => ({
  calls: [] as Call[],
  cached: null as ServerPage | null,
  profiles: [] as ServerProfile[],
  route: { name: '', params: {} as Record<string, string>, query: {} as Record<string, string> },
}))
const route = reactive(mocks.route)
vi.mock('vue-router', () => ({ useRoute: () => route }))
vi.mock('@/modules/server/browseCache', () => ({
  emptyServerPage: () => ({ albums: [], artists: [], songs: [], hasMore: false }),
  cachedServerPage: async () => mocks.cached,
  loadServerPage: (_profile: ServerProfile, request: ServerBrowseRequest, options?: { force?: boolean }) => {
    const reply = deferred<ServerPage>()
    mocks.calls.push({ request, force: !!options?.force, reply })
    return reply.promise
  },
}))
vi.mock('@/stores/server', () => ({
  useServerStore: () => ({
    loadError: null,
    ensureLoaded: async () => {},
    profileById: (id: string) => mocks.profiles.find(profile => profile.id === id) ?? null,
  }),
}))
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }) }))

const { useServerDetail } = await import('../useServerDetail')

const page = (name: string): ServerPage => ({
  albums: [{ profileId: 'p', id: 'a', name, artist: '', coverUrl: null, songCount: 1, playlist: false }],
  artists: [], songs: [], hasMore: false,
})

describe('useServerDetail', () => {
  let scope: ReturnType<typeof effectScope>

  beforeEach(() => {
    scope = effectScope()
    mocks.calls = []
    mocks.cached = null
    mocks.profiles = [{ id: 'p', label: 'NAS', baseUrl: 'https://music.test/', username: 'u', enabled: true, revision: 1 }]
    Object.assign(route, {
      name: 'server-album', params: { profileId: 'p', id: 'a' }, query: { name: 'From the list', cover: 'cover.jpg' },
    })
  })
  afterEach(() => { scope.stop() })

  const start = () => scope.run(() => useServerDetail('album', result => result.albums[0]))!

  it('shows the name and cover from the list until the album arrives', async () => {
    const detail = start()
    expect([detail.title.value, detail.coverUrl.value]).toEqual(['From the list', 'cover.jpg'])
    await flushPromises()
    expect(detail.ready.value).toBe(false)

    mocks.calls[0].reply.resolve(page('Real name'))
    await flushPromises()
    expect([detail.title.value, detail.coverUrl.value]).toEqual(['Real name', 'cover.jpg'])
    expect([detail.ready.value, detail.loading.value]).toEqual([true, false])
  })

  it('keeps the saved album on screen when the server cannot be reached', async () => {
    mocks.cached = page('Saved')
    const detail = start()
    await flushPromises()
    expect([detail.title.value, detail.ready.value, detail.loading.value]).toEqual(['Saved', true, true])

    mocks.calls[0].reply.reject(new Error('API error: subsonic:network'))
    await flushPromises()
    expect(detail.title.value).toBe('Saved')
    expect(String(detail.error.value)).toContain('subsonic:network')
  })

  it('ignores the previous album when it answers after another was opened', async () => {
    const detail = start()
    await flushPromises()
    route.params = { profileId: 'p', id: 'b' }
    route.query = { name: 'Second' }
    await nextTick()
    await flushPromises()
    mocks.calls[0].reply.resolve(page('First'))
    await flushPromises()
    expect([detail.title.value, detail.ready.value]).toEqual(['Second', false])

    mocks.calls[1].reply.resolve(page('Second, loaded'))
    await flushPromises()
    expect(detail.title.value).toBe('Second, loaded')
  })

  it('reports a removed account without asking any server', async () => {
    mocks.profiles = []
    const detail = start()
    await flushPromises()
    expect(String(detail.error.value)).toContain('subsonic:unavailable')
    expect([detail.loading.value, mocks.calls.length]).toEqual([false, 0])
  })
})
