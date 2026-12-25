import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { modOf } from '@/modules/mods/__tests__/fixtures'
import type { InstalledMod } from '@/modules/mods/types'
import { createInvokeRouter, deferred } from '@/stores/__tests__/storeTestUtils'

const mocks = vi.hoisted(() => ({ router: null as ReturnType<typeof createInvokeRouter> | null }))
vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => mocks.router!.invoke(command, args),
}))
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }) }))

const { modAllows, useModsStore } = await import('..')
const source = { name: '源', methods: ['search'] } as unknown as InstalledMod['contributions']['source']

describe('mods store', () => {
  let router: ReturnType<typeof createInvokeRouter>

  beforeEach(() => {
    router = createInvokeRouter()
    mocks.router = router
    setActivePinia(createPinia())
  })

  it('lists what is running and what offers music', async () => {
    const list = [
      modOf({ id: 'a.on', allowed: ['source'], contributions: { source } }),
      modOf({ id: 'a.refused', contributions: { source } }),
      modOf({ id: 'a.off', allowed: ['source'], contributions: { source }, over: { running: false } }),
    ]
    router.on('mod_connect', () => list)
    const store = useModsStore()
    await store.connect('zh-CN')
    expect(store.ready).toBe(true)
    expect(store.running.map(mod => mod.manifest.id)).toEqual(['a.on', 'a.refused'])
    expect(store.sources.map(mod => mod.manifest.id)).toEqual(['a.on'])
    expect(store.withPermission('source')).toHaveLength(1)
    expect(modAllows(store.find('a.off')!, 'source')).toBe(false)
    expect(store.find('a.none')).toBeNull()
  })

  it('stays empty when mods are not available', async () => {
    router.on('mod_connect', () => { throw new Error('no directory') })
    router.on('mod_set_language', () => { throw new Error('no directory') })
    const store = useModsStore()
    await store.connect('en')
    await store.speak('ja')
    expect(store.ready).toBe(false)
    expect(store.mods).toEqual([])
  })

  it('reads once more when something changed while it was reading', async () => {
    const first = deferred<InstalledMod[]>()
    router.on('mod_list', () => first.promise, () => [modOf({ id: 'a.second' })])
    const store = useModsStore()
    const reading = store.refresh()
    void store.refresh()
    void store.refresh()
    first.resolve([modOf({ id: 'a.first' })])
    await reading
    expect(router.callsOf('mod_list')).toHaveLength(2)
    expect(store.mods[0].manifest.id).toBe('a.second')
  })

  it('reports who is in use, once per change', () => {
    router.on('mod_set_busy', () => null)
    const store = useModsStore()
    store.setBusy('player', ['a.b', 'a.a'])
    store.setBusy('pages', ['a.a'])
    store.setBusy('player', [])
    store.setBusy('pages', [])
    expect(router.callsOf('mod_set_busy').map(call => call.args?.modIds)).toEqual([['a.a', 'a.b'], ['a.a'], []])
  })
})
