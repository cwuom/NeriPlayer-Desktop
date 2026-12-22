import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { MemoryStorage } from '@/modules/__tests__/memoryStorage'
import { DISLIKED_SONGS_LIMIT, decodeDislikedKeys, useDislikedSongsStore } from '@/stores/heartbeat/dislikedSongs'

vi.mock('@/utils/logger', () => ({
  createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }),
}))

const song = (id: number) => ({ id: `netease:${id}` })

describe('useDislikedSongsStore', () => {
  let storage: MemoryStorage

  beforeEach(() => {
    setActivePinia(createPinia())
    storage = new MemoryStorage()
    vi.stubGlobal('localStorage', storage)
  })

  it('toggles a mark and persists it', () => {
    const store = useDislikedSongsStore()
    expect(store.toggle(song(1))).toBe(true)
    expect(store.isDisliked(song(1))).toBe(true)
    expect(JSON.parse(storage.getItem('neri:heartbeat-disliked')!)).toEqual(['netease:1'])
    expect(store.toggle(song(1))).toBe(false)
    expect(store.isDisliked(song(1))).toBe(false)
  })

  it('drops the oldest marks past the limit instead of the newest', () => {
    storage.setItem('neri:heartbeat-disliked', JSON.stringify(
      Array.from({ length: DISLIKED_SONGS_LIMIT }, (_, index) => `netease:${index}`)))
    const store = useDislikedSongsStore()
    store.toggle(song(9999))
    expect(store.keys).toHaveLength(DISLIKED_SONGS_LIMIT)
    expect(store.isDisliked(song(9999))).toBe(true)
    expect(store.isDisliked(song(0))).toBe(false)
  })

  it('ignores corrupt or malformed storage', () => {
    expect(decodeDislikedKeys('{oops')).toEqual([])
    expect(decodeDislikedKeys('{"a":1}')).toEqual([])
    expect(decodeDislikedKeys('["a", 1, " ", "a", "b"]')).toEqual(['a', 'b'])
  })
})
