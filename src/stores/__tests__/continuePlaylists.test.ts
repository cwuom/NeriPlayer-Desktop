import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { useContinuePlaylistsStore } from '../continuePlaylists'

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
  listeners: [] as [string, () => void][],
  settings: { internationalizationEnabled: false },
}))
vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke, convertFileSrc: (path: string) => `asset:${path}` }))
vi.mock('@tauri-apps/api/event', () => ({
  listen: async (event: string, handler: () => void) => { mocks.listeners.push([event, handler]); return () => {} },
}))
vi.mock('@/stores/settings', () => ({ useSettingsStore: () => mocks.settings }))

const usage = [
  { id: '1', source: 'netease', name: '网易歌单', coverUrl: 'https://cover.test/1.jpg', trackCount: 2, lastOpenedAt: 3, openCount: 1 },
  { id: '2', source: 'local', name: '本地', coverUrl: '', trackCount: 1, lastOpenedAt: 2, openCount: 1 },
  { id: '3', source: 'youtubeMusic', browseId: 'VLx', name: 'YT', coverUrl: '', trackCount: 4, lastOpenedAt: 1, openCount: 1 },
]
const replies: Record<string, () => unknown> = {}

beforeEach(() => {
  setActivePinia(createPinia())
  mocks.listeners.length = 0
  mocks.settings.internationalizationEnabled = false
  replies.get_playlist_usage_stats = () => usage
  replies.get_home_local_playlists = () => [{ id: 2, name: '本地', cover_url: '/music/cover.jpg', track_count: 6 }]
  mocks.invoke.mockReset().mockImplementation(async (command: string) => replies[command]())
})

const emit = (event: string) => mocks.listeners.forEach(([name, handler]) => { if (name === event) handler() })

describe('continuePlaylists store', () => {
  it('uses current local playlists and hides YouTube outside international mode', async () => {
    const store = useContinuePlaylistsStore()
    await store.load()
    expect(store.playlists.map(playlist => playlist.key)).toEqual(['netease:1', 'local:2'])
    expect(store.playlists[1]).toMatchObject({ coverUrl: 'asset:/music/cover.jpg', trackCount: 6 })
  })

  it('reloads when playlists or open records change, listening only once', async () => {
    const store = useContinuePlaylistsStore()
    await store.start()
    await store.start()
    expect(mocks.listeners.map(([event]) => event).sort())
      .toEqual(['playlist-usage-changed', 'playlists-changed', 'playlists-changed'])
    const calls = (command: string) => mocks.invoke.mock.calls.filter(([name]) => name === command).length
    expect([calls('get_playlist_usage_stats'), calls('get_home_local_playlists')]).toEqual([1, 1])
    // 只是打开了一次歌单，本地歌单不用重读
    emit('playlist-usage-changed')
    expect([calls('get_playlist_usage_stats'), calls('get_home_local_playlists')]).toEqual([2, 1])
    emit('playlists-changed')
    expect([calls('get_playlist_usage_stats'), calls('get_home_local_playlists')]).toEqual([3, 2])
  })

  it('keeps the previous list when a refresh fails', async () => {
    const store = useContinuePlaylistsStore()
    await store.load()
    replies.get_playlist_usage_stats = () => { throw new Error('offline') }
    await store.load()
    expect(store.playlists).toHaveLength(2)
  })

  it('still lists remote playlists when only the local ones fail', async () => {
    replies.get_home_local_playlists = () => { throw new Error('locked') }
    const store = useContinuePlaylistsStore()
    await store.load()
    expect(store.playlists.map(playlist => playlist.key)).toEqual(['netease:1'])
  })

  it('ignores a slower earlier request', async () => {
    const store = useContinuePlaylistsStore()
    let finishFirst!: (value: unknown) => void
    replies.get_playlist_usage_stats = () => new Promise(resolve => { finishFirst = resolve })
    const first = store.load()
    replies.get_playlist_usage_stats = () => usage
    await store.load()
    finishFirst([])
    await first
    expect(store.playlists).toHaveLength(2)
  })
})
