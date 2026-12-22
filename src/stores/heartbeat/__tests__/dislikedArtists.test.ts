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

const beyond = { name: 'Beyond', keys: ['netease-artist:11127', 'artist:beyond', 'beyond'] }

describe('disliked artists store', () => {
  let router: ReturnType<typeof createInvokeRouter>

  /** 快照是模块级状态，每个用例重新加载模块 */
  async function load(dislikedArtists?: DislikeEntry[]) {
    vi.resetModules()
    router = createInvokeRouter()
    mocks.invoke = router.invoke
    if (dislikedArtists) {
      router.on('load_user_data_snapshot', () => ({
        playbackState: null, history: { entries: [], deletions: [] }, lyricOffsets: {}, dislikedArtists,
        migrated: { playbackState: true, history: true, lyricOffsets: true },
      }))
      const { preloadUserData } = await import('@/modules/persistence/userData')
      await preloadUserData(undefined)
    }
    const { useDislikedArtistsStore } = await import('../dislikedArtists')
    return useDislikedArtistsStore()
  }

  beforeEach(() => setActivePinia(createPinia()))

  it('starts from the synced list and removes every key that marks the artist', async () => {
    const store = await load([entry('artist:beyond'), entry('beyond'), entry('netease-artist:1')])
    expect(store.isDisliked(beyond)).toBe(true)

    router.on('set_artist_dislike', () => [entry('netease-artist:1')])
    await expect(store.toggle(beyond)).resolves.toBe(false)
    expect(router.callsOf('set_artist_dislike')[0].args).toEqual({
      keys: ['artist:beyond', 'beyond'], name: 'Beyond', disliked: false,
    })
    expect(store.isDisliked(beyond)).toBe(false)
    expect(store.entries).toHaveLength(1)
  })

  it('marks with the id key and keeps the old list when saving fails', async () => {
    const store = await load()
    router.on('set_artist_dislike', () => [entry('netease-artist:11127')], () => { throw new Error('locked') })
    await expect(store.toggle(beyond)).resolves.toBe(true)
    expect(router.callsOf('set_artist_dislike')[0].args).toEqual({
      keys: ['netease-artist:11127'], name: 'Beyond', disliked: true,
    })
    await expect(store.toggle(beyond)).rejects.toThrow('locked')
    expect(store.isDisliked(beyond)).toBe(true)
  })

  it('replaces the list after recording skips and returns the artists to announce', async () => {
    const store = await load()
    const counted = entry('artist:a', { permanent: false, suppressCount: 1, suppressUsed: 1 })
    const updated = { ...counted, suppressUsed: 2 }
    router.on('record_artist_dislike_outcome', () => ({ entries: [updated], released: [updated] }))
    await expect(store.recordOutcome([], [counted])).resolves.toEqual([updated])
    expect(store.entries).toEqual([updated])
  })

  it('rereads after a sync only with a database, and survives a failed read', async () => {
    const detached = await load()
    await detached.reload()
    expect(router.calls).toHaveLength(0)

    setActivePinia(createPinia())
    const store = await load([entry('artist:a')])
    router.on('get_disliked_artists', () => { throw new Error('busy') }, () => [entry('artist:b')])
    await store.reload()
    expect(store.entries[0].key).toBe('artist:a')
    await store.reload()
    expect(store.entries[0].key).toBe('artist:b')
  })
})
