import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { deferred, flushPromises } from '@/stores/__tests__/storeTestUtils'
import { cachedServerCatalog, clearServerSnapshots, loadServerCatalog, retainServerSnapshots } from '@/modules/server/browseCache'
import type { ServerPage, ServerProfile } from '@/modules/server/types'
import { useStorageSettings } from '../useStorageSettings'
import type { SettingsIpc } from '../settingsShared'

const mocks = vi.hoisted(() => ({ stored: new Map<string, unknown>(), browse: null as (() => Promise<unknown>) | null }))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: async () => mocks.browse!() }))
vi.mock('@/stores/toast', () => ({ useToastStore: () => ({ show() {}, success() {}, error() {} }) }))
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }) }))
vi.mock('@/modules/persistence/persistentCache', () => ({
  getCachedValue: async (_bucket: string, key: string) => mocks.stored.get(key) ?? null,
  setCachedValue: async (_bucket: string, key: string, value: unknown) => { mocks.stored.set(key, value) },
}))

const profile = { id: '11111111-1111-4111-8111-111111111111', revision: 1 } as ServerProfile
const page = (id: string) => ({ albums: [{ id }], artists: [], songs: [], hasMore: false }) as unknown as ServerPage

describe('clearing the server browse cache', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    mocks.stored.clear()
    clearServerSnapshots()
    retainServerSnapshots([profile])
  })

  it('leaves nothing behind from loads that overlap with it', async () => {
    const beforeClearing = deferred<unknown>()
    mocks.browse = () => beforeClearing.promise
    const loading = loadServerCatalog(profile, 'albums')
    await flushPromises()

    const clearing = deferred<{ clearedBytes: number; failedCount: number }>()
    const { clearStorageCache } = useStorageSettings({
      clearStorageCache: () => clearing.promise, getStorageUsage: async () => ({}),
    } as unknown as SettingsIpc)
    const cleared = clearStorageCache({ serverBrowse: true } as Parameters<typeof clearStorageCache>[0])
    // 后端还在清理时，之前开始的读取回来了
    beforeClearing.resolve(page('old'))
    await loading
    clearing.resolve({ clearedBytes: 1, failedCount: 0 })
    await cleared

    expect(mocks.stored.size).toBe(0)
    expect(await cachedServerCatalog(profile, 'albums')).toBeNull()
  })
})
