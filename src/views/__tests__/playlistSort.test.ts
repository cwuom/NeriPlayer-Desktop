// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, nextTick, reactive, ref, type App, type Component } from 'vue'
import { flushPromises } from '@/stores/__tests__/storeTestUtils'
import type { TrackInfo } from '@/types/track'
import { installMemoryStorage } from '@/utils/__tests__/memoryStorage'

const mocks = vi.hoisted(() => ({
  route: null as unknown as { params: Record<string, string> },
  invoke: vi.fn(),
  playAll: vi.fn(),
  loadTracks: vi.fn(),
  writeCache: vi.fn(),
  trackPlays: vi.fn(),
}))
const blank = vi.hoisted(() => () => ({ default: { render: () => null } }))

vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke }))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }))
vi.mock('vue-router', () => ({ useRoute: () => mocks.route, useRouter: () => ({ push: vi.fn(), back: vi.fn() }) }))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key, locale: { value: 'en' } }) }))
vi.mock('@/i18n', () => ({ default: { global: { t: (key: string) => key } } }))
vi.mock('@/stores/player', () => ({
  usePlayerStore: () => ({ currentTrack: null, playAll: mocks.playAll, prefetchPlaybackTracks: vi.fn(), prefetchIntent: vi.fn() }),
  displayAlbum: (album: string) => album,
  tracePlaybackUi: vi.fn(),
}))
vi.mock('@/stores/playbackStats', () => ({ usePlaybackStatsStore: () => ({ trackPlays: mocks.trackPlays }) }))
vi.mock('@/stores/auth', () => ({
  useAuthStore: () => ({ statusConfirmed: true, netease: { loggedIn: false, accountId: null } }),
}))
vi.mock('@/stores/download', () => ({
  useDownloadStore: () => ({
    initEvents: vi.fn(), loadDownloads: vi.fn(), isDownloaded: () => false, isDownloading: () => false,
  }),
}))
vi.mock('@/stores/settings', () => ({ useSettingsStore: () => ({ doubleClickPlay: false }) }))
vi.mock('@/stores/biliVideoParts', () => ({ useBiliVideoPartsStore: () => ({ request: vi.fn() }) }))
vi.mock('@/stores/lan', () => ({ useLanStore: () => ({ active: false }) }))
vi.mock('@/stores/toast', () => ({ useToastStore: () => ({ success: vi.fn(), error: vi.fn(), show: vi.fn() }) }))
vi.mock('@/stores/localPlaylists', () => ({
  useLocalPlaylistsStore: () => ({
    playlists: [{ id: '13', name: 'Mine', track_count: 3, cover_url: null }],
    load: vi.fn(), loadTracks: mocks.loadTracks, rememberedTracks: () => undefined,
  }),
}))
vi.mock('@/composables/usePlaylistFavorite', () => ({
  usePlaylistFavorite: () => ({ isFavorite: ref(false), busy: ref(false), toggle: vi.fn(), syncLoaded: vi.fn() }),
}))
vi.mock('@/composables/useNeteaseCloudSongs', () => ({
  onNeteaseAccountChanged: vi.fn(),
  useNeteaseCloudSongs: () => ({
    tracks: ref([]), incomplete: ref(false), loadingMore: ref(false), refreshing: ref(false), loginRequired: ref(false),
    failed: ref(false), loading: ref(false), error: ref(null), totalCount: ref(0), usedBytes: ref(0), maxBytes: ref(0),
  }),
}))
vi.mock('@/composables/selection/useSelectionActions', () => ({ useSelectionActions: () => ({}) }))
vi.mock('@/composables/useTrackDownloadMenu', () => ({
  useTrackDownloadMenu: () => ({ downloadMenuItem: ref({ id: 'download', label: 'download' }), downloadFromMenu: vi.fn() }),
}))
vi.mock('@/composables/useLocateCurrentTrack', () => ({
  useLocateCurrentTrack: () => ({ fabVisible: ref(false), locate: vi.fn() }),
}))
vi.mock('@/modules/library/playlistDetailCache', async importOriginal => ({
  ...await importOriginal<typeof import('@/modules/library/playlistDetailCache')>(),
  previewCachedDetail: () => ({ markFresh: vi.fn(), shown: async () => false }),
  writePlaylistDetailCache: mocks.writeCache,
}))
vi.mock('@/modules/library/playlistUsage', () => ({ recordPlaylistOpen: vi.fn() }))
vi.mock('@/components/AddToPlaylistDialog.vue', blank)
vi.mock('@/components/BilibiliCoverImage.vue', blank)
vi.mock('@/components/LocateTrackFab.vue', blank)
vi.mock('@/components/TrackSelectionToolbar.vue', blank)
vi.mock('@/components/library/LocalPlaylistNeteaseSync.vue', blank)
vi.mock('@/components/library/TrackListHeader.vue', blank)
vi.mock('@/components/mods/app/ModContextMenu.vue', blank)
vi.mock('@/components/ui/ExpandableText.vue', blank)
vi.mock('@/components/ui/M3Dialog.vue', blank)

let app: App | null = null
async function open(view: Component, id: string) {
  mocks.route = reactive({ params: { id } })
  app = createApp(view)
  app.mount(document.body.appendChild(document.createElement('div')))
  await flushPromises()
}

const titles = () => [...document.querySelectorAll('.track-title')].map(title => title.textContent)
const button = (title: string) => document.querySelector<HTMLButtonElement>(`button[title="${title}"]`)!
async function choose(label: string) {
  button('library.playlist_sort').click()
  await nextTick()
  const choice = [...document.querySelectorAll<HTMLButtonElement>('[role="menuitemradio"]')].find(item => item.textContent?.includes(label))
  choice!.click()
  await flushPromises()
}

beforeEach(() => {
  vi.clearAllMocks()
  installMemoryStorage()
  vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} })
})
afterEach(() => {
  app?.unmount()
  app = null
  document.body.innerHTML = ''
  vi.unstubAllGlobals()
})

describe('sorting a NetEase playlist', () => {
  beforeEach(() => mocks.invoke.mockResolvedValue({
    playlist: {
      name: 'List', trackCount: 3,
      tracks: [{ id: 1, name: 'B' }, { id: 2, name: 'C' }, { id: 3, name: 'A' }],
      trackIds: [{ id: 1, at: 300 }, { id: 2, at: 100 }, { id: 3, at: 200 }],
    },
  }))

  it('shows and plays the chosen order, and opens the same way next time', async () => {
    const view = (await import('../NeteasePlaylistView.vue')).default
    await open(view, '7')
    expect(titles()).toEqual(['B', 'C', 'A'])

    await choose('library.playlist_sort_added')
    expect(titles()).toEqual(['B', 'A', 'C'])
    await choose('library.playlist_sort_oldest')
    expect(titles()).toEqual(['C', 'A', 'B'])
    await choose('library.playlist_sort_newest')
    expect(titles()).toEqual(['B', 'A', 'C'])
    document.querySelector<HTMLButtonElement>('.play-all-btn')!.click()
    expect(mocks.playAll.mock.calls[0]![0].map((track: TrackInfo) => track.title)).toEqual(['B', 'A', 'C'])

    app!.unmount()
    document.body.innerHTML = ''
    await open(view, '7')
    expect(titles()).toEqual(['B', 'A', 'C'])
  })

  // 收藏快照会比较曲目的添加时间，写进曲目会让每张收藏都重新上传
  it('keeps the added times beside the songs, in the original order', async () => {
    await open((await import('../NeteasePlaylistView.vue')).default, '7')
    await choose('library.local_sort_title')
    const saved = mocks.writeCache.mock.calls[0]![1]
    expect(saved.addedTimes).toEqual({ 'netease:1': 300, 'netease:2': 100, 'netease:3': 200 })
    expect(saved.tracks.map((track: TrackInfo) => track.title)).toEqual(['B', 'C', 'A'])
    expect(saved.tracks.some((track: TrackInfo) => 'addedAt' in track)).toBe(false)
  })
})

describe('sorting a local playlist', () => {
  it('shows on every song what the playlist is sorted by', async () => {
    const day = new Date(2026, 11, 24, 8).getTime()
    mocks.loadTracks.mockResolvedValue(['B', 'C', 'A'].map((title, index) => ({
      id: `local:${title}`, title, artist: '', album: '', durationMs: 1, coverUrl: '', audioUrl: '', addedAt: index ? day : 0,
    })))
    mocks.trackPlays.mockResolvedValue([
      { playCount: 2, totalListenMs: 90_000, lastPlayedAt: Date.now() }, null, { playCount: 5, totalListenMs: 30_000, lastPlayedAt: day },
    ])
    const details = () => [...document.querySelectorAll('.track-sort-detail')].map(detail => detail.textContent)
    await open((await import('../LocalPlaylistView.vue')).default, '13')
    expect(details()).toEqual([])

    await choose('library.playlist_sort_plays')
    expect(titles()).toEqual(['A', 'B', 'C'])
    expect(details()).toEqual(['stats.times', 'stats.times', 'library.playlist_sort_never_played'])

    await choose('library.playlist_sort_listened')
    expect(titles()).toEqual(['B', 'A', 'C'])
    expect(details()).toEqual(['stats.duration_m', 'stats.duration_s', 'library.playlist_sort_never_played'])

    await choose('library.playlist_sort_played')
    expect(details()).toEqual(['recent.just_now', new Date(day).toLocaleDateString('en'), 'library.playlist_sort_never_played'])

    await choose('library.playlist_sort_added')
    expect(titles()).toEqual(['C', 'A', 'B'])
    expect(details()).toEqual([new Date(day).toLocaleDateString('en'), new Date(day).toLocaleDateString('en'), ''])
    expect(document.querySelector<HTMLElement>('.track-sort-detail')!.title).not.toBe('')

    await choose('library.local_sort_title')
    expect(details()).toEqual([])
  })

  it('locks dragging until the playlist is back in its own order', async () => {
    mocks.loadTracks.mockResolvedValue(['B', 'C', 'A'].map(title => ({
      id: `local:${title}`, title, artist: '', album: '', durationMs: 1, coverUrl: '', audioUrl: '',
    })))
    await open((await import('../LocalPlaylistView.vue')).default, '13')
    button('common.multi_select').click()
    await nextTick()
    const handles = () => [...document.querySelectorAll<HTMLButtonElement>('.track-drag-handle')]
    expect(handles().map(handle => handle.disabled)).toEqual([false, false, false])

    await choose('library.local_sort_title')
    expect(titles()).toEqual(['A', 'B', 'C'])
    expect(handles().map(handle => handle.disabled)).toEqual([true, true, true])
    expect(handles()[0]!.title).toBe('library.playlist_reorder_locked')

    await choose('library.local_sort_default')
    expect(titles()).toEqual(['B', 'C', 'A'])
    expect(handles().map(handle => handle.disabled)).toEqual([false, false, false])
    expect(mocks.invoke).not.toHaveBeenCalledWith('reorder_playlist_tracks', expect.anything())
  })
})
