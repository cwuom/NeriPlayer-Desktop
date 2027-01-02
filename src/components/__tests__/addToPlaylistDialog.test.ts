// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia } from 'pinia'
import { createApp, h, type App } from 'vue'
import { createInvokeRouter, flushPromises } from '@/stores/__tests__/storeTestUtils'
import type { TrackInfo } from '@/types/track'
import AddToPlaylistDialog from '../AddToPlaylistDialog.vue'

const mocks = vi.hoisted(() => ({
  router: null as ReturnType<typeof import('@/stores/__tests__/storeTestUtils').createInvokeRouter> | null,
}))
vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => mocks.router!.invoke(command, args),
}))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))
vi.mock('@/i18n', () => ({ default: { global: { t: (key: string) => key } } }))
vi.mock('@/utils/logger', () => ({
  createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }),
}))
vi.mock('@/stores/toast', () => ({ useToastStore: () => ({ show() {}, success() {}, error() {} }) }))

const track = (id: string, source?: string): TrackInfo => ({
  id, title: id, artist: 'A', album: '', durationMs: 1000, coverUrl: '', audioUrl: '', source,
}) as TrackInfo

let app: App | null = null

describe('AddToPlaylistDialog', () => {
  beforeEach(() => {
    mocks.router = createInvokeRouter()
    mocks.router.on('list_playlists', () => [{ id: 7, name: 'Mix', track_count: 0 }])
    mocks.router.on('add_tracks_to_playlist', () => undefined)
  })

  afterEach(() => {
    app?.unmount()
    app = null
    document.body.innerHTML = ''
  })

  it('tells the page only when the songs are really in the playlist', async () => {
    const tracks = [track('netease:1'), track('netease:2')]
    const added = vi.fn()
    mocks.router = createInvokeRouter()
    mocks.router.on('list_playlists', () => [{ id: 7, name: 'Mix', track_count: 0 }])
    mocks.router.on('add_tracks_to_playlist', () => { throw new Error('disk') }, () => 2)
    app = createApp(() => h(AddToPlaylistDialog, { open: true, tracks, onAdded: added }))
    app.use(createPinia()).mount(document.body.appendChild(document.createElement('div')))
    await flushPromises()
    const row = [...document.querySelectorAll<HTMLElement>('.atp-dialog .atp-item')].find(item => item.textContent?.includes('Mix'))!
    row.click()
    await flushPromises()
    document.querySelector<HTMLElement>('.atp-close-btn')!.click()
    expect(added).not.toHaveBeenCalled()
    row.click()
    await flushPromises()
    expect(added).toHaveBeenCalledExactlyOnceWith(tracks)
  })

  it.each([
    { keepAddedAt: true, count: 2, command: 'add_tracks_to_playlist' },
    { keepAddedAt: true, count: 1, command: 'add_tracks_to_playlist' },
    { keepAddedAt: false, count: 1, command: 'add_to_playlist' },
  ])('asks to keep the added times only for an import: $count, $keepAddedAt', async ({ keepAddedAt, count, command }) => {
    const tracks = [track('netease:1'), track('netease:2')].slice(0, count).map((item, index) => ({ ...item, addedAt: 900 - index }))
    mocks.router!.on('add_to_playlist', () => undefined)
    app = createApp(() => h(AddToPlaylistDialog, { open: true, tracks, keepAddedAt }))
    app.use(createPinia()).mount(document.body.appendChild(document.createElement('div')))
    await flushPromises()
    const row = [...document.querySelectorAll<HTMLElement>('.atp-dialog .atp-item')].find(item => item.textContent?.includes('Mix'))!
    row.click()
    await flushPromises()
    expect(mocks.router!.callsOf(command)).toHaveLength(1)
    if (!keepAddedAt) return
    const sent = mocks.router!.callsOf(command)[0].args as { keepAddedAt: boolean, tracks: Array<{ added_at: number }> }
    expect(sent.keepAddedAt).toBe(true)
    expect(sent.tracks.map(item => item.added_at)).toEqual([900, 899].slice(0, count))
  })

  // 存成 local 的歌同步时会被当作只在本机有的文件而跳过
  it('saves every song under its own platform so that sync does not skip it', async () => {
    const tracks = [
      track('subsonic:v1:11111111-1111-4111-8111-111111111111:QWJD', 'subsonic'),
      track('subsonic:v1:11111111-1111-4111-8111-111111111111:qwjd'),
      track('netease:1'),
      track('local:/a.mp3', 'local'),
    ]
    app = createApp(() => h(AddToPlaylistDialog, { open: true, tracks }))
    app.use(createPinia()).mount(document.body.appendChild(document.createElement('div')))
    await flushPromises()

    const row = [...document.querySelectorAll<HTMLElement>('.atp-dialog button, .atp-dialog [role="button"], .atp-dialog .atp-item')]
      .find(item => item.textContent?.includes('Mix'))
    row!.click()
    await flushPromises()

    const saved = mocks.router!.callsOf('add_tracks_to_playlist')[0].args as { tracks: Array<{ id: string; source: string }> }
    expect(saved.tracks.map(item => item.source)).toEqual(['subsonic', 'subsonic', 'netease', 'local'])
    expect(saved.tracks.map(item => item.id)).toEqual(tracks.map(item => item.id))
  })

  it('says that the playlists could not be read and loads them after Retry', async () => {
    mocks.router!.set('list_playlists', () => { throw 'Database error: unable to open database file' },
      () => [{ id: 7, name: 'Mix', track_count: 0 }])
    app = createApp(() => h(AddToPlaylistDialog, { open: true, tracks: [track('netease:1')] }))
    app.use(createPinia()).mount(document.body.appendChild(document.createElement('div')))
    await flushPromises()
    const dialog = document.querySelector('.atp-dialog')!
    expect(dialog.textContent).toContain('library.load_failed_reason')
    expect(dialog.textContent).not.toContain('library.playlist_empty_title')

    dialog.querySelector<HTMLElement>('.load-failed-retry')!.click()
    await flushPromises()
    expect(dialog.querySelector('.load-failed')).toBeNull()
    expect(dialog.textContent).toContain('Mix')
  })
})
