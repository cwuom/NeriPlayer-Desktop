import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { DislikeEntry } from '@/modules/netease/dislikedArtists'
import { createInvokeRouter } from '@/stores/__tests__/storeTestUtils'
import { useDislikedSongsStore } from '../dislikedSongs'
import { useDislikesStore } from '../dislikes'

const mocks = vi.hoisted(() => ({ invoke: null as null | ((command: string, args?: Record<string, unknown>) => Promise<unknown>) }))
vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => mocks.invoke!(command, args),
}))
vi.mock('@/utils/logger', () => ({
  createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }),
}))

const song = (id: number) => ({ id: `netease:${id}`, title: `Song ${id}`, artist: 'A / B' })

function entry(key: string, kind: DislikeEntry['kind'] = 'SONG'): DislikeEntry {
  return {
    key, kind, permanent: true, suppressCount: null, suppressUsed: 0, blockUntilMs: null,
    createdAtMs: 1, updatedAtMs: 1, title: null, subtitle: null,
  }
}

describe('useDislikedSongsStore', () => {
  let router: ReturnType<typeof createInvokeRouter>

  beforeEach(() => {
    setActivePinia(createPinia())
    router = createInvokeRouter()
    mocks.invoke = router.invoke
  })

  it('counts songs marked on another device, but not artists with the same key', () => {
    useDislikesStore().entries = [entry('netease:1'), entry('netease:2', 'ARTIST')]
    const store = useDislikedSongsStore()
    expect(store.isDisliked(song(1))).toBe(true)
    expect(store.isDisliked(song(2))).toBe(false)
    expect(store.isDisliked(null)).toBe(false)
  })

  it('writes marks to the shared list and keeps the state when saving fails', async () => {
    const store = useDislikedSongsStore()
    router.on('set_song_dislike', () => [entry('netease:1')], () => { throw new Error('locked') }, () => [])
    await expect(store.toggle(song(1))).resolves.toBe(true)
    expect(router.callsOf('set_song_dislike')[0].args).toEqual({
      key: 'netease:1', title: 'Song 1', artist: 'A / B', disliked: true,
    })
    await expect(store.toggle(song(1))).rejects.toThrow('locked')
    expect(store.isDisliked(song(1))).toBe(true)
    await expect(store.toggle(song(1))).resolves.toBe(false)
    expect(router.callsOf('set_song_dislike')[2].args).toMatchObject({ disliked: false })
    expect(store.isDisliked(song(1))).toBe(false)
  })
})
