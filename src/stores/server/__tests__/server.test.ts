import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createInvokeRouter, deferred, flushPromises } from '@/stores/__tests__/storeTestUtils'
import type { ServerProfile } from '@/modules/server/types'

const mocks = vi.hoisted(() => ({ router: null as ReturnType<typeof createInvokeRouter> | null }))
vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => mocks.router!.invoke(command, args),
}))
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }) }))

const { useServerStore } = await import('..')

const profile = (id: string, overrides: Partial<ServerProfile> = {}): ServerProfile => ({
  id, label: id, baseUrl: 'https://music.test/', username: 'u', enabled: true, revision: 1, ...overrides,
})

describe('server store', () => {
  let router: ReturnType<typeof createInvokeRouter>

  beforeEach(() => {
    router = createInvokeRouter()
    mocks.router = router
    setActivePinia(createPinia())
  })

  it('loads the accounts once and falls back to the first enabled server', async () => {
    router.on('list_subsonic_servers', () => [profile('off', { enabled: false }), profile('a'), profile('b')])
    const store = useServerStore()
    await Promise.all([store.ensureLoaded(), store.ensureLoaded()])
    await store.ensureLoaded()
    expect(router.callsOf('list_subsonic_servers')).toHaveLength(1)
    expect(store.libraryProfile?.id).toBe('a')

    store.pickedProfileId = 'b'
    expect(store.libraryProfile?.id).toBe('b')
    expect(store.profileById('off')).toBeNull()
  })

  it('keeps a failed load apart from having no servers, and retries on the next visit', async () => {
    router.on('list_subsonic_servers', () => { throw new Error('API error: subsonic:storage') }, () => [])
    const store = useServerStore()
    await store.ensureLoaded()
    expect(store.loaded).toBe(false)
    expect(store.loadError).toBeInstanceOf(Error)

    await store.ensureLoaded()
    expect(store.loaded).toBe(true)
    expect(store.loadError).toBeNull()
    expect(store.hasServers).toBe(false)
  })

  it('ignores a list that was read before an account was added', async () => {
    const pending = deferred<ServerProfile[]>()
    router.on('list_subsonic_servers', () => pending.promise)
    router.on('add_subsonic_server', () => profile('new'))
    const store = useServerStore()
    const loading = store.ensureLoaded()
    await store.add({ label: '', address: 'https://music.test', username: 'u', password: 'p' })
    pending.resolve([])
    await loading
    await flushPromises()
    expect(store.profiles.map(item => item.id)).toEqual(['new'])
  })

  it('sends the revision it saw when updating and forgets selections of a removed server', async () => {
    router.on('list_subsonic_servers', () => [profile('a'), profile('b')])
    router.on('update_subsonic_server', () => profile('b', { label: 'Renamed', revision: 2 }))
    router.on('remove_subsonic_server', () => null)
    const store = useServerStore()
    await store.ensureLoaded()

    await store.update(store.profiles[1], 'Renamed', '')
    expect(router.callsOf('update_subsonic_server')[0].args).toEqual({ id: 'b', label: 'Renamed', password: '', expectedRevision: 1 })
    expect(store.profiles[1]).toMatchObject({ label: 'Renamed', revision: 2 })

    store.pickedProfileId = 'b'
    store.exploreProfileId = 'b'
    await store.remove(store.profiles[1])
    expect(store.libraryProfile?.id).toBe('a')
    expect(store.exploreProfileId).toBeNull()
  })

  it('leaves the list untouched when the server rejects the login', async () => {
    router.on('list_subsonic_servers', () => [profile('a')])
    router.on('add_subsonic_server', () => { throw new Error('API error: subsonic:auth') })
    const store = useServerStore()
    await store.ensureLoaded()
    await expect(store.add({ label: '', address: 'x', username: 'u', password: 'p' })).rejects.toThrow('auth')
    expect(store.profiles).toHaveLength(1)
  })
})
