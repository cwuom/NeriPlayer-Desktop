import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'
import { MemoryStorage } from '@/modules/__tests__/memoryStorage'
import type { DislikeEntry } from '@/modules/netease/dislikedArtists'
import { useDislikedArtistsStore } from '@/stores/heartbeat/dislikedArtists'
import { createInvokeRouter, deferred, flushPromises } from '@/stores/__tests__/storeTestUtils'
import type { TrackInfo } from '@/types/track'
import { ARTIST_LOOKUP_TIMEOUT_MS, useArtistDislike } from '../sheet/useArtistDislike'

const mocks = vi.hoisted(() => ({
  router: null as ReturnType<typeof import('@/stores/__tests__/storeTestUtils').createInvokeRouter> | null,
  toasts: [] as string[],
  auth: { netease: { loggedIn: true } },
}))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => mocks.router!.invoke(command, args),
}))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))
vi.mock('@/utils/logger', () => ({
  createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }),
}))
vi.mock('@/stores/auth', () => ({ useAuthStore: () => mocks.auth }))
vi.mock('@/stores/toast', () => ({
  useToastStore: () => ({
    show: (text: string) => { mocks.toasts.push(text) },
    error: (text: string) => { mocks.toasts.push(`error:${text}`) },
  }),
}))

function track(id: string, artist: string, syncPayload?: Record<string, unknown>): TrackInfo {
  return { id, title: id, artist, album: '', durationMs: 1000, coverUrl: '', audioUrl: '', syncPayload } as TrackInfo
}

function detail(id: number, ...artists: Array<[number, string]>) {
  return { songs: [{ id, ar: artists.map(([artistId, name]) => ({ id: artistId, name })) }] }
}

function entry(key: string): DislikeEntry {
  return {
    key, kind: 'ARTIST', permanent: true, suppressCount: null, suppressUsed: 0, blockUntilMs: null,
    createdAtMs: 1, updatedAtMs: 1, title: null, subtitle: null,
  }
}

describe('useArtistDislike', () => {
  const current = ref<TrackInfo | null>(null)
  const loadDetail = vi.fn<(songId: number) => Promise<unknown>>()

  beforeEach(() => {
    setActivePinia(createPinia())
    vi.stubGlobal('localStorage', new MemoryStorage())
    mocks.router = createInvokeRouter()
    mocks.toasts = []
    mocks.auth = { netease: { loggedIn: true } }
    loadDetail.mockReset()
  })
  afterEach(() => {
    vi.useRealTimers()
    vi.unstubAllGlobals()
  })

  it('looks up the artist id before marking a single artist, and undoes it on the next click', async () => {
    current.value = track('netease:1', 'Beyond')
    loadDetail.mockResolvedValue(detail(1, [11127, 'Beyond']))
    mocks.router!.on('set_artist_dislike', () => [entry('netease-artist:11127')], () => [])
    const dislike = useArtistDislike(() => current.value, loadDetail)
    const openPicker = vi.fn()

    await dislike.activate(openPicker)
    expect(mocks.router!.callsOf('set_artist_dislike')[0].args).toMatchObject({ keys: ['netease-artist:11127'], disliked: true })
    expect(dislike.marked.value).toHaveLength(1)

    await dislike.activate(openPicker)
    expect(mocks.router!.callsOf('set_artist_dislike')[1].args).toMatchObject({ keys: ['netease-artist:11127'], disliked: false })
    expect(dislike.marked.value).toHaveLength(0)
    expect(loadDetail).toHaveBeenCalledOnce()
    expect(openPicker).not.toHaveBeenCalled()
    expect(mocks.toasts).toEqual(['player.heartbeat_dislike_artist_added', 'player.heartbeat_dislike_artist_removed'])
  })

  it('opens the picker instead of marking anyone when the song has several artists', async () => {
    current.value = track('netease:2', 'A-Lin / 林俊杰')
    loadDetail.mockResolvedValue(detail(2, [7, 'A-Lin'], [3684, '林俊杰']))
    const dislike = useArtistDislike(() => current.value, loadDetail)
    const openPicker = vi.fn()
    await dislike.activate(openPicker)
    expect(openPicker).toHaveBeenCalledOnce()
    expect(mocks.router!.calls).toHaveLength(0)
    expect(dislike.choices.value.map(choice => choice.keys[0])).toEqual(['netease-artist:7', 'netease-artist:3684'])
  })

  it('opens the picker for a collaboration where only one artist has an id', async () => {
    current.value = track('netease:8', 'Alpha / Beta')
    loadDetail.mockResolvedValue(detail(8, [7, 'Alpha'], [0, 'Beta']))
    mocks.router!.on('set_artist_dislike', () => [entry('artist:beta')])
    const dislike = useArtistDislike(() => current.value, loadDetail)
    const openPicker = vi.fn()
    await dislike.activate(openPicker)
    expect(openPicker).toHaveBeenCalledOnce()
    expect(mocks.router!.calls).toHaveLength(0)

    await dislike.toggle(dislike.choices.value[1])
    expect(mocks.router!.callsOf('set_artist_dislike')[0].args).toMatchObject({ keys: ['artist:beta'], disliked: true })
    expect(dislike.marked.value.map(choice => choice.name)).toEqual(['Beta'])
  })

  it('falls back to name keys from the original artist when the lookup fails or takes too long', async () => {
    vi.useFakeTimers()
    current.value = track('netease:3', '我改过的名字', { originalArtist: '周杰伦' })
    mocks.router!.on('set_artist_dislike', () => [entry('artist:周杰伦')])
    loadDetail.mockReturnValueOnce(new Promise(() => {})).mockRejectedValueOnce(new Error('offline'))
    const dislike = useArtistDislike(() => current.value, loadDetail)

    const pending = dislike.activate(vi.fn())
    expect(dislike.waiting.value).toBe(true)
    await vi.advanceTimersByTimeAsync(ARTIST_LOOKUP_TIMEOUT_MS)
    await pending
    expect(dislike.waiting.value).toBe(false)
    expect(mocks.router!.callsOf('set_artist_dislike')[0].args).toMatchObject({ keys: ['artist:周杰伦'] })

    // 没查到不记成结果，下次再查
    await dislike.resolveArtists()
    expect(loadDetail).toHaveBeenCalledTimes(2)
  })

  it('does nothing when the song changes during the lookup', async () => {
    current.value = track('netease:4', 'A')
    const lookup = deferred<unknown>()
    loadDetail.mockReturnValueOnce(lookup.promise)
    const dislike = useArtistDislike(() => current.value, loadDetail)
    const pending = dislike.activate(vi.fn())
    current.value = track('netease:5', 'B')
    lookup.resolve(detail(4, [1, 'A']))
    await pending
    expect(mocks.router!.calls).toHaveLength(0)
    expect(dislike.choices.value.map(choice => choice.keys[0])).toEqual(['artist:b'])
  })

  it('reports a failed save and accepts another try', async () => {
    current.value = track('netease:6', 'A')
    loadDetail.mockResolvedValue(detail(6, [1, 'A']))
    mocks.router!.on('set_artist_dislike', () => { throw new Error('locked') }, () => [entry('netease-artist:1')])
    const dislike = useArtistDislike(() => current.value, loadDetail)
    await dislike.activate(vi.fn())
    expect(mocks.toasts).toEqual(['error:player.heartbeat_dislike_artist_failed'])
    await dislike.activate(vi.fn())
    expect(useDislikedArtistsStore().entries).toHaveLength(1)
  })

  it('is unavailable for other sources and without a NetEase login', async () => {
    current.value = track('bilibili:BV1', 'A')
    const dislike = useArtistDislike(() => current.value, loadDetail)
    expect(dislike.choices.value).toEqual([])
    await dislike.activate(vi.fn())
    await flushPromises()
    expect(loadDetail).not.toHaveBeenCalled()

    mocks.auth = { netease: { loggedIn: false } }
    current.value = track('netease:7', 'A')
    expect(useArtistDislike(() => current.value, loadDetail).choices.value).toEqual([])
  })
})
