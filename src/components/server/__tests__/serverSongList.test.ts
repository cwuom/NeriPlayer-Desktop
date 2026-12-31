// @vitest-environment happy-dom
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, h, nextTick, ref, type App } from 'vue'
import type { TrackInfo } from '@/types/track'
import ServerSongList from '../ServerSongList.vue'

const mocks = vi.hoisted(() => ({
  dialog: null as { open: boolean, tracks: TrackInfo[], emit: (event: string, ...args: unknown[]) => void } | null,
}))

vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))
vi.mock('@/i18n', () => ({ default: { global: { t: (key: string) => key } } }))
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }) }))
vi.mock('@/stores/player', () => ({ usePlayerStore: () => ({ currentTrack: null, isPlaying: false, prefetchIntent() {} }) }))
vi.mock('@/stores/download', () => ({ useDownloadStore: () => ({}) }))
vi.mock('@/stores/likedSongs', () => ({ useLikedSongsStore: () => ({}) }))
vi.mock('@/components/TrackContextMenu.vue', () => ({ default: { render: () => null } }))
vi.mock('@/components/mods/app/ModSelectionMenu.vue', () => ({ default: { render: () => null } }))
vi.mock('@/components/AddToPlaylistDialog.vue', () => ({
  default: {
    props: ['open', 'tracks'],
    emits: ['update:open', 'added'],
    setup(props: { open: boolean, tracks: TrackInfo[] }, { emit }: { emit: (event: string, ...args: unknown[]) => void }) {
      return () => {
        mocks.dialog = { open: props.open, tracks: props.tracks, emit }
        return null
      }
    },
  },
}))

const track = (id: string) => ({ id, title: id, artist: 'A', album: '', durationMs: 1000, coverUrl: '', audioUrl: '' }) as TrackInfo

let app: App | null = null

describe('songs selected in a server list', () => {
  const list = ref<{ enterSelectionMode: () => void, selectionMode: boolean } | null>(null)
  const button = (title: string) => document.querySelector<HTMLButtonElement>(`.selection-btn[title="${title}"]`)!

  beforeEach(async () => {
    vi.stubGlobal('IntersectionObserver', class { observe() {} disconnect() {} })
    app = createApp({ render: () => h(ServerSongList, { ref: list, tracks: [track('a'), track('b')] }) })
    app.use(createPinia()).mount(document.body.appendChild(document.createElement('div')))
    list.value!.enterSelectionMode()
    await nextTick()
    button('common.select_all').click()
    await nextTick()
    button('common.playlist_selected').click()
    await nextTick()
  })

  afterEach(() => {
    app?.unmount()
    app = null
    document.body.innerHTML = ''
    vi.unstubAllGlobals()
  })

  it('stay selected while a playlist is chosen and when that is cancelled', async () => {
    expect(mocks.dialog).toMatchObject({ open: true, tracks: [{ id: 'a' }, { id: 'b' }] })
    mocks.dialog!.emit('update:open', false)
    await nextTick()
    expect(list.value!.selectionMode).toBe(true)
    expect(document.querySelectorAll('.track-item.selected')).toHaveLength(2)
  })

  it('are let go once they are in a playlist', async () => {
    mocks.dialog!.emit('added', mocks.dialog!.tracks)
    await nextTick()
    expect(list.value!.selectionMode).toBe(false)
  })

  it('can be queued next and saved as favorites from the keyboard', () => {
    for (const title of ['common.play_next_selected', 'common.favorite_selected']) {
      expect(button(title).tagName).toBe('BUTTON')
      expect(button(title).disabled).toBe(false)
      expect(button(title).getAttribute('aria-label')).toBe(title)
    }
  })
})
