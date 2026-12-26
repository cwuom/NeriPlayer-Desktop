import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { MemoryStorage } from '@/modules/__tests__/memoryStorage'
import { useGitHubProxyStore } from '@/stores/update/githubProxy'
import { createInvokeRouter, deferred, flushPromises } from '../../__tests__/storeTestUtils'

const mocks = vi.hoisted(() => ({
  router: null as ReturnType<typeof import('../../__tests__/storeTestUtils').createInvokeRouter> | null,
  warnings: [] as string[],
}))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => mocks.router!.invoke(command, args),
}))
vi.mock('@/utils/logger', () => ({
  createLogger: () => ({ trace() {}, debug() {}, info() {}, warn: (text: string) => { mocks.warnings.push(text) }, error() {} }),
}))

const BUILT_IN = ['https://gh-proxy.com/', 'https://gh-proxy.org/']
const CUSTOM = 'https://proxy.example.com/'

const sent = () => mocks.router!.callsOf('update_set_proxies').map(call => call.args?.proxies)

function reopen() {
  setActivePinia(createPinia())
  return useGitHubProxyStore()
}

describe('GitHub proxy store', () => {
  beforeEach(() => {
    vi.stubGlobal('localStorage', new MemoryStorage())
    mocks.router = createInvokeRouter()
    mocks.router.on('update_set_proxies', () => undefined)
    mocks.warnings = []
  })

  afterEach(() => {
    vi.unstubAllGlobals()
  })

  it('is off until the user turns it on, and tells the backend to allow nothing', async () => {
    const store = reopen()
    expect(store.enabled).toBe(false)
    expect(store.address).toBe('')
    await store.apply()
    expect(sent()).toEqual([[]])
  })

  it('tells the backend right away about every change and remembers it', async () => {
    const store = reopen()
    store.setEnabled(true)
    await flushPromises()
    store.setAddress(CUSTOM)
    await flushPromises()
    expect(store.hosts).toEqual(['proxy.example.com'])
    expect(reopen()).toMatchObject({ enabled: true, address: CUSTOM })

    store.setAddress('')
    await flushPromises()
    store.setEnabled(false)
    await flushPromises()
    expect(sent()).toEqual([BUILT_IN, [CUSTOM], BUILT_IN, []])
    expect(reopen()).toMatchObject({ enabled: false, address: '' })
  })

  it('sends changes one after another so the last one wins', async () => {
    const first = deferred<undefined>()
    mocks.router!.set('update_set_proxies', () => first.promise, () => undefined)
    const store = reopen()
    store.setEnabled(true)
    await flushPromises()
    store.setEnabled(false)
    store.setAddress(CUSTOM)
    const settled = store.apply()
    await flushPromises()
    expect(sent()).toEqual([BUILT_IN])

    first.resolve(undefined)
    await settled
    expect(sent()).toEqual([BUILT_IN, [], [], []])
  })

  it('reports a change the backend did not take, and the next one still goes through', async () => {
    mocks.router!.set('update_set_proxies', () => { throw { code: 'unknown', message: 'refused' } }, () => undefined)
    const store = reopen()
    store.setEnabled(true)
    await flushPromises()
    expect(mocks.warnings).toEqual(['apply GitHub proxies failed: refused'])
    await store.apply()
    expect(sent()).toEqual([BUILT_IN, BUILT_IN])
  })

  it('stays off when the saved address cannot be read, instead of moving on to proxies nobody agreed to', () => {
    localStorage.setItem('neri.update.githubProxyEnabled', '1')
    localStorage.setItem('neri.update.githubProxyAddress', 'http://proxy.example.com')
    expect(reopen()).toMatchObject({ enabled: false, address: '' })
  })

  it('works without storage for as long as the app runs', async () => {
    const blocked = () => { throw new Error('storage is blocked') }
    vi.stubGlobal('localStorage', { getItem: blocked, setItem: blocked, removeItem: blocked })
    const store = reopen()
    store.setEnabled(true)
    store.setAddress('')
    await flushPromises()
    expect(store.enabled).toBe(true)
    expect(sent().at(-1)).toEqual(BUILT_IN)
  })
})
