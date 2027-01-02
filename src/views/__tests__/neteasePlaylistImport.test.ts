// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, nextTick, reactive, ref, type App } from 'vue'
import { flushPromises } from '@/stores/__tests__/storeTestUtils'
import type { TrackInfo } from '@/types/track'
import { installMemoryStorage } from '@/utils/__tests__/memoryStorage'
import NeteasePlaylistView from '../NeteasePlaylistView.vue'

type Attrs = Record<string, unknown>
const mocks = vi.hoisted(() => ({
  dialog: {} as Attrs, toolbar: {} as Attrs, menu: {} as Attrs, writeCache: vi.fn(),
  timed: null as unknown as () => TrackInfo[] | null,
}))
const { capture, blank } = vi.hoisted(() => ({
  capture: (keep: (attrs: Attrs) => void) => ({
    default: { inheritAttrs: false, render(this: { $attrs: Attrs }) { keep({ ...this.$attrs }); return null } },
  }),
  blank: () => ({ default: { render: () => null } }),
}))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: async () => ({
    playlist: {
      name: 'Mix', trackCount: 3,
      tracks: [{ id: 1, name: 'a' }, { id: 2, name: 'b' }, { id: 3, name: 'c' }],
      trackIds: [{ id: 1, at: 900 }, { id: 2, at: 500 }, { id: 3, at: 100 }],
    },
  }),
}))
vi.mock('vue-router', () => ({ useRoute: () => reactive({ params: { id: '111' } }), useRouter: () => ({ push: vi.fn(), back: vi.fn() }) }))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key, locale: { value: 'en' } }) }))
vi.mock('@/i18n', () => ({ default: { global: { t: (key: string) => key } } }))
vi.mock('@/stores/player', () => ({ usePlayerStore: () => ({ currentTrack: null }) }))
vi.mock('@/stores/playbackStats', () => ({ usePlaybackStatsStore: () => ({ trackPlays: vi.fn() }) }))
vi.mock('@/stores/auth', () => ({ useAuthStore: () => ({ statusConfirmed: true, netease: { loggedIn: false, accountId: null } }) }))
vi.mock('@/stores/download', () => ({
  useDownloadStore: () => ({
    initEvents: vi.fn(), loadDownloads: vi.fn(), isDownloaded: () => false, isDownloading: () => false, downloading: new Map(),
  }),
}))
vi.mock('@/stores/settings', () => ({ useSettingsStore: () => ({ doubleClickPlay: false }) }))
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
vi.mock('@/composables/selection/useSelectionActions', () => ({
  useSelectionActions: (_selected: unknown, _leave: unknown, timed: () => TrackInfo[] | null) => { mocks.timed = timed; return {} },
}))
vi.mock('@/composables/useLocateCurrentTrack', () => ({ useLocateCurrentTrack: () => ({ fabVisible: ref(false), locate: vi.fn() }) }))
vi.mock('@/modules/library/playlistDetailCache', async importOriginal => ({
  ...await importOriginal<typeof import('@/modules/library/playlistDetailCache')>(),
  previewCachedDetail: () => ({ markFresh: vi.fn(), shown: async () => false }),
  writePlaylistDetailCache: mocks.writeCache,
}))
vi.mock('@/modules/library/playlistUsage', () => ({ recordPlaylistOpen: vi.fn() }))
vi.mock('@/components/AddToPlaylistDialog.vue', () => capture(attrs => { mocks.dialog = attrs }))
vi.mock('@/components/TrackSelectionToolbar.vue', () => capture(attrs => { mocks.toolbar = attrs }))
vi.mock('@/components/mods/app/ModContextMenu.vue', () => capture(attrs => { mocks.menu = attrs }))
vi.mock('@/components/BilibiliCoverImage.vue', blank)
vi.mock('@/components/LocateTrackFab.vue', blank)
vi.mock('@/components/library/TrackListHeader.vue', blank)
vi.mock('@/components/ui/ExpandableText.vue', blank)

let app: App | null = null
beforeEach(() => {
  vi.clearAllMocks()
  installMemoryStorage()
})
afterEach(() => {
  app?.unmount()
  app = null
  document.body.innerHTML = ''
})

async function act(attrs: Attrs, listener: string, ...args: unknown[]) {
  (attrs[listener] as (...values: unknown[]) => void)(...args)
  await nextTick()
}
async function open() {
  app = createApp(NeteasePlaylistView)
  app.mount(document.body.appendChild(document.createElement('div')))
  await flushPromises()
}
async function selectFrom(row: number) {
  document.querySelectorAll('.track-item')[row]!.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true }))
  await nextTick()
  await act(mocks.menu, 'onClick', { id: 'select' })
}
const sentToDialog = () => (mocks.dialog.tracks as TrackInfo[]).map(track => [track.id, track.addedAt])

describe('adding songs of a NetEase playlist to a local playlist', () => {
  it('keeps the NetEase times for the whole playlist but not for a few picked songs', async () => {
    await open()
    expect(mocks.writeCache.mock.calls[0]![1].addedTimes).toEqual({ 'netease:1': 900, 'netease:2': 500, 'netease:3': 100 })

    await selectFrom(1)
    await act(mocks.toolbar, 'onPlaylist')
    expect(sentToDialog()).toEqual([['netease:2', undefined]])
    expect(mocks.dialog['keep-added-at']).toBe(false)
    expect(mocks.timed()).toBeNull()

    await act(mocks.toolbar, 'onSelectAll')
    await act(mocks.toolbar, 'onPlaylist')
    expect(sentToDialog()).toEqual([['netease:1', 900], ['netease:2', 500], ['netease:3', 100]])
    expect(mocks.dialog['keep-added-at']).toBe(true)
    expect(mocks.timed()?.map(track => track.addedAt)).toEqual([900, 500, 100])
  })
  // 后端以收到的顺序为准去微调时间，按页面排序交过去会把网易云的时间改乱
  it('sends the whole playlist in its own order even when the page is sorted', async () => {
    localStorage.setItem('neri:playlist-sort', JSON.stringify({ 'netease:111': { by: 'title', descending: true } }))
    await open()
    expect([...document.querySelectorAll('.track-title')].map(title => title.textContent)).toEqual(['c', 'b', 'a'])

    await selectFrom(0)
    await act(mocks.toolbar, 'onSelectAll')
    await act(mocks.toolbar, 'onPlaylist')
    expect(sentToDialog()).toEqual([['netease:1', 900], ['netease:2', 500], ['netease:3', 100]])
    expect(mocks.timed()?.map(track => track.id)).toEqual(['netease:1', 'netease:2', 'netease:3'])
  })
})
