// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, reactive, ref, type App, type Component } from 'vue'
import { deferred, flushPromises } from '@/stores/__tests__/storeTestUtils'
import type { TrackInfo } from '@/types/track'

const mocks = vi.hoisted(() => ({
  route: null as unknown as { params: Record<string, string> },
  invoke: vi.fn(),
  recordPlaylistOpen: vi.fn(),
  loadArtistSourceTracks: vi.fn(),
  auth: { statusConfirmed: true, netease: { loggedIn: false, accountId: null as string | null } },
  writeCache: vi.fn(),
}))
const blank = vi.hoisted(() => () => ({ default: { render: () => null } }))

vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke }))
vi.mock('vue-router', () => ({ useRoute: () => mocks.route, useRouter: () => ({ push: vi.fn(), back: vi.fn() }) }))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key, locale: { value: 'en' } }) }))
vi.mock('@/i18n', () => ({ default: { global: { t: (key: string) => key } } }))
vi.mock('@/stores/player', () => ({ usePlayerStore: () => ({ currentTrack: null }) }))
vi.mock('@/stores/auth', () => ({ useAuthStore: () => mocks.auth }))
vi.mock('@/stores/download', () => ({
  useDownloadStore: () => ({
    initEvents: vi.fn(), loadDownloads: vi.fn(), isDownloaded: () => false, isDownloading: () => false,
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
vi.mock('@/composables/selection/useSelectionActions', () => ({ useSelectionActions: () => ({}) }))
vi.mock('@/composables/useLocateCurrentTrack', () => ({
  useLocateCurrentTrack: () => ({ fabVisible: ref(false), locate: vi.fn() }),
}))
vi.mock('@/modules/library/playlistDetailCache', async importOriginal => ({
  ...await importOriginal<typeof import('@/modules/library/playlistDetailCache')>(),
  previewCachedDetail: () => ({ markFresh: vi.fn(), shown: async () => false }),
  writePlaylistDetailCache: mocks.writeCache,
}))
vi.mock('@/modules/library/playlistUsage', () => ({ recordPlaylistOpen: mocks.recordPlaylistOpen }))
vi.mock('@/modules/library/localArtists', async importOriginal => ({
  ...await importOriginal<typeof import('@/modules/library/localArtists')>(),
  loadArtistSourceTracks: mocks.loadArtistSourceTracks,
}))
vi.mock('@/components/AddToPlaylistDialog.vue', blank)
vi.mock('@/components/BilibiliCoverImage.vue', blank)
vi.mock('@/components/LocateTrackFab.vue', blank)
vi.mock('@/components/TrackContextMenu.vue', blank)
vi.mock('@/components/TrackSelectionToolbar.vue', blank)
vi.mock('@/components/library/TrackListHeader.vue', blank)
vi.mock('@/components/mods/app/ModContextMenu.vue', blank)
vi.mock('@/components/ui/ExpandableText.vue', blank)

let app: App | null = null
function mount(view: Component) {
  app = createApp(view)
  app.mount(document.body.appendChild(document.createElement('div')))
}

beforeEach(() => {
  vi.clearAllMocks()
  mocks.auth.statusConfirmed = true
  Object.assign(mocks.auth.netease, { loggedIn: false, accountId: null })
})
afterEach(() => {
  app?.unmount()
  app = null
  document.body.innerHTML = ''
})

// 离场动画期间旧页面还活着，此时才返回的结果必须记到它自己头上
describe('playlist open records', () => {
  it('files a Netease playlist under its own id after the route moved on', async () => {
    const detail = deferred<unknown>()
    mocks.invoke.mockReturnValue(detail.promise)
    mocks.route = reactive({ params: { id: '111' } })
    mount((await import('../NeteasePlaylistView.vue')).default)
    await flushPromises()

    mocks.route.params = { id: '222' }
    detail.resolve({ playlist: { name: 'First', trackCount: 1, tracks: [{ id: 1, name: 'song' }] } })
    await flushPromises()
    expect(mocks.recordPlaylistOpen).toHaveBeenCalledOnce()
    expect(String(mocks.recordPlaylistOpen.mock.calls[0]![0].id)).toBe('111')
    expect(mocks.recordPlaylistOpen.mock.calls[0]![0].name).toBe('First')
  })

  it('files a local artist under its own name after the route moved on', async () => {
    const source = deferred<TrackInfo[]>()
    mocks.loadArtistSourceTracks.mockReturnValue(source.promise)
    mocks.route = reactive({ params: { name: 'Aimer' } })
    mount((await import('../LocalArtistView.vue')).default)
    await flushPromises()

    mocks.route.params = {}
    source.resolve([{ id: 'local:1', title: 'song', artist: 'Aimer', album: '', durationMs: 1000, coverUrl: '', audioUrl: '' }])
    await flushPromises()
    expect(mocks.recordPlaylistOpen).toHaveBeenCalledWith(expect.objectContaining({ name: 'Aimer', trackCount: 1 }))
  })
})

describe('radar playlist cache', () => {
  const RADAR_ID = '3136952023'

  async function openRadar(duringRequest: () => void = () => {}) {
    const detail = deferred<unknown>()
    mocks.invoke.mockReturnValue(detail.promise)
    mocks.route = reactive({ params: { id: RADAR_ID } })
    mount((await import('../NeteasePlaylistView.vue')).default)
    duringRequest()
    detail.resolve({ playlist: { name: 'Radar', trackCount: 1, tracks: [{ id: 1, name: 'song' }] } })
    await flushPromises()
  }

  it('is written under the account that asked for it', async () => {
    Object.assign(mocks.auth.netease, { loggedIn: true, accountId: '1001' })
    await openRadar()
    expect(mocks.writeCache).toHaveBeenCalledOnce()
    expect(mocks.writeCache.mock.calls[0]![0]).toMatch(/^netease-playlist:3136952023:uid-/)
  })

  // 收进托盘后重建页面时，登录状态还没查回来，界面显示未登录，请求用的却是已登录的会话
  it.each([
    ['until the login check is back', () => {}],
    ['even if the check comes back during the request', () => { mocks.auth.statusConfirmed = true }],
  ])('never files songs under the guest %s', async (_when, duringRequest) => {
    mocks.auth.statusConfirmed = false
    await openRadar(duringRequest)
    expect(mocks.recordPlaylistOpen).toHaveBeenCalledOnce()
    expect(mocks.writeCache).not.toHaveBeenCalled()
  })

  // 还不知道是哪个账号，或者请求途中换了号：存下来就可能给另一个账号看到
  it.each([
    ['the account id is unknown', null, () => {}],
    ['the account changed meanwhile', '1001', () => { mocks.auth.netease.accountId = '1002' }],
  ])('is skipped when %s', async (_reason, accountId, duringRequest) => {
    Object.assign(mocks.auth.netease, { loggedIn: true, accountId })
    await openRadar(duringRequest)
    expect(mocks.recordPlaylistOpen).toHaveBeenCalledOnce()
    expect(mocks.writeCache).not.toHaveBeenCalled()
  })
})
