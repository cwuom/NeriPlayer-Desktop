// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, nextTick, reactive, type App } from 'vue'
import type { TrackInfo } from '@/types/track'

const track = (id: string) => ({ id, title: id, artist: 'A', source: 'netease' }) as TrackInfo

function createPlayer() {
  return reactive({
    currentTrack: track('a'), queue: [track('a'), track('b')], queueIndex: 0, durationMs: 100_000, interpolatedProgress: 0,
    volume: 0.5, repeatMode: 'off', isPlaying: true, isLoadingAudio: false, isLoadingAudioSlow: false, seekTo: vi.fn(),
    addPositionView: vi.fn(() => () => {}),
  })
}

const mocks = vi.hoisted(() => ({ player: null as unknown as ReturnType<typeof createPlayer> }))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))
vi.mock('@/stores/player', () => ({ usePlayerStore: () => mocks.player }))
vi.mock('@/stores/listenTogether', () => ({ useListenTogetherStore: () => ({}) }))
vi.mock('@/stores/lan', () => ({ useLanStore: () => ({}) }))
vi.mock('@/stores/likedSongs', () => ({ useLikedSongsStore: () => ({ isTrackLiked: () => false }) }))
vi.mock('@/stores/toast', () => ({ useToastStore: () => ({}) }))
vi.mock('@/composables/useProgressBarFill', () => ({ useProgressBarFill: () => ({ nextChangeMs: () => Infinity }) }))
vi.mock('@/composables/useShuffleModeButton', async () => {
  const { ref } = await import('vue')
  return { useShuffleModeButton: () => ({ mode: ref('off'), label: ref(''), badge: ref(''), searching: ref(false), cycle() {} }) }
})
vi.mock('@/modules/desktopLyrics/bridge', async () => ({ desktopLyricsOpen: (await import('vue')).ref(false) }))
vi.mock('@/components/BilibiliCoverImage.vue', () => ({ default: { render: () => null } }))

const { default: MiniPlayer } = await import('../../MiniPlayer.vue')

describe('dragging the mini player progress', () => {
  let app: App
  let bar: HTMLElement
  let captured: number | null

  beforeEach(async () => {
    mocks.player = createPlayer()
    app = createApp(MiniPlayer)
    app.mount(document.body.appendChild(document.createElement('div')))
    await nextTick()
    captured = null
    bar = document.querySelector<HTMLElement>('.progress-track')!
    Object.assign(bar, {
      getBoundingClientRect: () => ({ left: 0, width: 200 }),
      setPointerCapture: (id: number) => { captured = id },
      hasPointerCapture: (id: number) => captured === id,
      releasePointerCapture: () => { captured = null },
    })
  })
  afterEach(() => {
    app.unmount()
    document.body.innerHTML = ''
  })

  const pointer = (type: string, clientX: number) =>
    bar.dispatchEvent(new PointerEvent(type, { bubbles: true, pointerId: 3, clientX }))

  it('seeks to where the pointer is released', () => {
    pointer('pointerdown', 20)
    expect(captured).toBe(3)
    pointer('pointermove', 60)
    pointer('pointerup', 100)
    expect(mocks.player.seekTo.mock.calls).toEqual([[50_000]])
    expect(captured).toBeNull()
  })

  it('gives up the drag when the song changes, instead of seeking the new one', async () => {
    pointer('pointerdown', 20)
    Object.assign(mocks.player, { currentTrack: track('b'), queueIndex: 1 })
    await nextTick()
    expect(bar.classList.contains('dragging')).toBe(false)
    expect(captured).toBeNull()
    pointer('pointermove', 120)
    pointer('pointerup', 150)
    expect(mocks.player.seekTo).not.toHaveBeenCalled()

    pointer('pointerdown', 50)
    pointer('pointerup', 50)
    expect(mocks.player.seekTo.mock.calls).toEqual([[25_000]])
  })
})
