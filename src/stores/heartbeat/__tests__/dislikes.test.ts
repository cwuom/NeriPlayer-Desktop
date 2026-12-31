import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { DislikeEntry } from '@/modules/netease/dislikedArtists'
import { createInvokeRouter } from '@/stores/__tests__/storeTestUtils'

const mocks = vi.hoisted(() => ({ invoke: null as null | ((command: string, args?: Record<string, unknown>) => Promise<unknown>) }))
vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => mocks.invoke!(command, args),
}))
vi.mock('@/utils/logger', () => ({
  createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }),
}))

function entry(key: string, overrides: Partial<DislikeEntry> = {}): DislikeEntry {
  return {
    key, kind: 'ARTIST', permanent: true, suppressCount: null, suppressUsed: 0, blockUntilMs: null,
    createdAtMs: 1, updatedAtMs: 1, title: null, subtitle: null, ...overrides,
  }
}

describe('dislikes store', () => {
  let router: ReturnType<typeof createInvokeRouter>

  /** 快照是模块级状态，每个用例重新加载模块 */
  async function load(dislikes?: DislikeEntry[]) {
    vi.resetModules()
    router = createInvokeRouter()
    mocks.invoke = router.invoke
    if (dislikes) {
      router.on('load_user_data_snapshot', () => ({
        playbackState: null, history: { entries: [], deletions: [] }, lyricOffsets: {}, dislikes,
        migrated: { playbackState: true, history: true, lyricOffsets: true, dislikedSongs: true },
      }))
      const { preloadUserData } = await import('@/modules/persistence/userData')
      await preloadUserData(undefined)
    }
    const { useDislikesStore } = await import('../dislikes')
    return useDislikesStore()
  }

  beforeEach(() => setActivePinia(createPinia()))

  it('replaces the list after recording skips and returns the entries to announce', async () => {
    const store = await load()
    const counted = entry('artist:a', { permanent: false, suppressCount: 1, suppressUsed: 1 })
    const updated = { ...counted, suppressUsed: 2 }
    router.on('record_dislike_outcome', () => ({ entries: [updated], released: [updated] }))
    await expect(store.recordOutcome([], [counted])).resolves.toEqual([updated])
    expect(store.entries).toEqual([updated])
  })

  it('rereads after a sync only with a database, and survives a failed read', async () => {
    const detached = await load()
    await detached.reload()
    expect(router.calls).toHaveLength(0)

    setActivePinia(createPinia())
    const store = await load([entry('artist:a')])
    router.on('get_dislikes', () => { throw new Error('busy') }, () => [entry('artist:b')])
    await store.reload()
    expect(store.entries[0].key).toBe('artist:a')
    await store.reload()
    expect(store.entries[0].key).toBe('artist:b')
  })
})
