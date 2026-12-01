import { effectScope, nextTick, ref } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createInvokeRouter, deferred, flushPromises } from '@/stores/__tests__/storeTestUtils'
import type { PlaylistFavoriteTarget } from '@/modules/library/playlistFavorite'
import type { TrackInfo } from '@/types/track'
import { usePlaylistFavorite } from '../usePlaylistFavorite'

const mocks = vi.hoisted(() => ({
  router: null as ReturnType<typeof import('@/stores/__tests__/storeTestUtils').createInvokeRouter> | null,
  toasts: [] as string[],
  listeners: [] as { event: string, handler: () => void }[],
}))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => mocks.router!.invoke(command, args),
}))
vi.mock('@tauri-apps/api/event', () => ({
  listen: (event: string, handler: () => void) => {
    mocks.listeners.push({ event, handler })
    return Promise.resolve(() => { mocks.listeners = mocks.listeners.filter(entry => entry.handler !== handler) })
  },
}))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))
vi.mock('@/utils/logger', () => ({
  createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }),
}))
vi.mock('@/stores/toast', () => ({
  useToastStore: () => ({
    show: (text: string, type = 'info') => { mocks.toasts.push(`${type}:${text}`) },
    error: (text: string) => { mocks.toasts.push(`error:${text}`) },
  }),
}))

const track: TrackInfo = {
  id: 'netease:1', title: 'Song', artist: 'Artist', album: 'Album', durationMs: 1000, coverUrl: '', audioUrl: '',
}

function netease(id: string): PlaylistFavoriteTarget {
  return { source: 'netease', id, name: `歌单 ${id}`, trackCount: 1 }
}

describe('usePlaylistFavorite', () => {
  let router: ReturnType<typeof createInvokeRouter>

  beforeEach(() => {
    router = createInvokeRouter()
    mocks.router = router
    mocks.toasts = []
    mocks.listeners = []
  })

  it('stays unavailable until the playlist has loaded, then reads the saved state', async () => {
    const target = ref<PlaylistFavoriteTarget | null>(null)
    router.on('is_playlist_favorite', () => true)
    const favorite = usePlaylistFavorite(() => target.value, () => [track])
    await flushPromises()
    expect(router.callsOf('is_playlist_favorite')).toHaveLength(0)

    target.value = netease('1')
    await nextTick()
    await flushPromises()
    expect(favorite.isFavorite.value).toBe(true)
    expect(router.callsOf('is_playlist_favorite')[0].args).toEqual({
      playlist: { source: 'netease', id: '1', name: '歌单 1', trackCount: 1, coverUrl: '', fid: undefined, mid: undefined },
    })
  })

  it('drops a stale answer after switching to another playlist', async () => {
    const target = ref<PlaylistFavoriteTarget | null>(netease('1'))
    const slow = deferred<boolean>()
    router.on('is_playlist_favorite', () => slow.promise, () => false)
    const favorite = usePlaylistFavorite(() => target.value, () => [])
    await flushPromises()

    target.value = netease('2')
    await nextTick()
    await flushPromises()
    slow.resolve(true)
    await flushPromises()
    expect(favorite.isFavorite.value).toBe(false)
  })

  it('saves the track snapshot when favoriting and sends none when removing', async () => {
    const target = ref<PlaylistFavoriteTarget | null>(netease('1'))
    router.on('is_playlist_favorite', () => false)
    router.on('set_playlist_favorite', args => args?.favorite)
    const favorite = usePlaylistFavorite(() => target.value, () => [track])
    await flushPromises()

    await favorite.toggle()
    expect(favorite.isFavorite.value).toBe(true)
    const [added] = router.callsOf('set_playlist_favorite')
    expect(added.args?.favorite).toBe(true)
    expect(added.args?.tracks).toEqual([expect.objectContaining({ id: 'netease:1', duration_ms: 1000 })])

    await favorite.toggle()
    expect(favorite.isFavorite.value).toBe(false)
    expect(router.callsOf('set_playlist_favorite')[1].args?.tracks).toEqual([])
    expect(mocks.toasts).toEqual(['success:library.favorite_added', 'success:library.favorite_removed'])
  })

  it('keeps the state and reports the error when saving fails', async () => {
    router.on('is_playlist_favorite', () => false)
    router.on('set_playlist_favorite', () => { throw 'disk full' })
    const favorite = usePlaylistFavorite(() => netease('1'), () => [])
    await flushPromises()

    await favorite.toggle()
    expect(favorite.isFavorite.value).toBe(false)
    expect(favorite.busy.value).toBe(false)
    expect(mocks.toasts).toEqual(['error:disk full'])
  })

  it('blocks toggling until the saved state is known, so a saved playlist is not added twice', async () => {
    const state = deferred<boolean>()
    router.on('is_playlist_favorite', () => state.promise)
    router.on('set_playlist_favorite', args => args?.favorite)
    const favorite = usePlaylistFavorite(() => netease('1'), () => [track])
    await flushPromises()
    expect(favorite.busy.value).toBe(true)

    await favorite.toggle()
    expect(router.callsOf('set_playlist_favorite')).toHaveLength(0)

    state.resolve(true)
    await flushPromises()
    expect(favorite.busy.value).toBe(false)
    await favorite.toggle()
    expect(router.callsOf('set_playlist_favorite')[0].args?.favorite).toBe(false)
    expect(favorite.isFavorite.value).toBe(false)
  })

  it('stays disabled when the saved state cannot be read', async () => {
    router.on('is_playlist_favorite', () => { throw 'db locked' })
    router.on('set_playlist_favorite', args => args?.favorite)
    const favorite = usePlaylistFavorite(() => netease('1'), () => [track])
    await flushPromises()

    expect(favorite.busy.value).toBe(true)
    await favorite.toggle()
    expect(router.callsOf('set_playlist_favorite')).toHaveLength(0)
  })

  it('does not refresh once the detail page is gone, since the route already points elsewhere', async () => {
    router.on('is_playlist_favorite', () => true)
    router.on('refresh_playlist_favorite', () => true)
    const scope = effectScope()
    const favorite = scope.run(() => usePlaylistFavorite(() => netease('2'), () => [track]))!
    await flushPromises()
    scope.stop()

    favorite.syncLoaded()
    await flushPromises()
    expect(router.callsOf('refresh_playlist_favorite')).toHaveLength(0)
  })

  it('re-reads the saved state when a sync changes the favorites', async () => {
    router.on('is_playlist_favorite', () => false, () => true)
    const scope = effectScope()
    const favorite = scope.run(() => usePlaylistFavorite(() => netease('1'), () => [track]))!
    await flushPromises()
    expect(favorite.isFavorite.value).toBe(false)

    mocks.listeners.filter(entry => entry.event === 'playlists-changed').forEach(entry => entry.handler())
    await flushPromises()
    expect(favorite.isFavorite.value).toBe(true)

    scope.stop()
    expect(mocks.listeners).toHaveLength(0)
  })

  it('refreshes the saved snapshot after a full load and skips it before the playlist is known', async () => {
    const target = ref<PlaylistFavoriteTarget | null>(null)
    router.on('is_playlist_favorite', () => true)
    router.on('refresh_playlist_favorite', () => true)
    const favorite = usePlaylistFavorite(() => target.value, () => [track])

    favorite.syncLoaded()
    expect(router.callsOf('refresh_playlist_favorite')).toHaveLength(0)

    target.value = netease('1')
    favorite.syncLoaded()
    await flushPromises()
    expect(router.callsOf('refresh_playlist_favorite')).toHaveLength(1)
  })
})
