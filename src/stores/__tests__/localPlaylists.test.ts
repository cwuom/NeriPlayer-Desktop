import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { useLocalPlaylistsStore } from '../localPlaylists'

const mocks = vi.hoisted(() => ({ invoke: vi.fn(), listeners: new Map<string, () => void>() }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke, convertFileSrc: (path: string) => `asset:${path}` }))
vi.mock('@tauri-apps/api/event', () => ({
  listen: async (event: string, handler: () => void) => { mocks.listeners.set(event, handler); return () => {} },
}))

let list: () => unknown
const playlist = (id: string, name: string, extra = {}) => ({ id, name, track_count: 1, cover_url: null, ...extra })

beforeEach(() => {
  setActivePinia(createPinia())
  mocks.listeners.clear()
  list = () => [playlist('5', 'Road trip', { cover_url: '/music/cover.jpg' }), playlist('-1001', '我喜欢的音乐')]
  mocks.invoke.mockReset().mockImplementation(async (command: string, args?: { id: string }) =>
    command === 'get_home_local_playlists' ? list() : [{ id: `netease:${args?.id}`, title: 'Song', artist: 'A' }])
})

describe('local playlists', () => {
  it('lists the liked songs first and makes local covers loadable', async () => {
    const store = useLocalPlaylistsStore()
    await store.load()
    expect(store.playlists.map(item => item.id)).toEqual(['-1001', '5'])
    expect(store.playlists[1].cover_url).toBe('asset:/music/cover.jpg')
    expect([store.loading, store.failed]).toEqual([false, false])
  })

  it('reloads when playlists change, listening only once', async () => {
    const store = useLocalPlaylistsStore()
    await Promise.all([store.start(), store.start()])
    expect(mocks.invoke).toHaveBeenCalledTimes(1)
    mocks.listeners.get('playlists-changed')!()
    expect(mocks.invoke).toHaveBeenCalledTimes(2)
  })

  it('keeps the list when a refresh fails and recovers on the next one', async () => {
    const store = useLocalPlaylistsStore()
    await store.load()
    const working = list
    list = () => { throw new Error('locked') }
    await store.load()
    expect([store.failed, store.playlists.length]).toEqual([true, 2])
    list = working
    await store.load()
    expect(store.failed).toBe(false)
  })

  it('ignores a slower earlier request', async () => {
    const store = useLocalPlaylistsStore()
    let finishFirst!: (value: unknown) => void
    const working = list
    list = () => new Promise(resolve => { finishFirst = resolve })
    const first = store.load()
    list = working
    await store.load()
    finishFirst([])
    await first
    expect(store.playlists).toHaveLength(2)
  })

  it('remembers the tracks of the lists opened last', async () => {
    const store = useLocalPlaylistsStore()
    expect(store.rememberedTracks('1')).toBeUndefined()
    for (const id of ['1', '2', '3', '4', '5', '6']) await store.loadTracks(id)
    await store.loadTracks('1')
    await store.loadTracks('7')
    expect(store.rememberedTracks('1')?.map(track => track.id)).toEqual(['netease:1'])
    expect(store.rememberedTracks('2')).toBeUndefined()
  })
})
