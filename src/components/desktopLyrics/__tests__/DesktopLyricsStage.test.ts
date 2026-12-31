// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, h, nextTick, reactive, type App } from 'vue'
import DesktopLyricsStage from '../DesktopLyricsStage.vue'
import type { DesktopLyricsFrameLine } from '@/modules/desktopLyrics/frame'
import { normalizeDesktopLyricsStyle, type DesktopLyricsKaraoke } from '@/modules/desktopLyrics/style'

const FRAME_MS = 1000 / 60
const TEXT_WIDTH = 400

let app: App | null = null
let frames = 0

function line(startMs: number, words: Array<[number, number, string]> = [], durationMs = 0): DesktopLyricsFrameLine {
  return {
    startMs, durationMs, text: words.map(word => word[2]).join('') || `line ${startMs}`,
    words: words.map(([start, duration, text]) => ({ startMs: start, durationMs: duration, text })),
    translation: '', roman: '',
  }
}

async function show(options: { lines: DesktopLyricsFrameLine[], karaoke?: DesktopLyricsKaraoke, rate?: number, boxWidth?: number }) {
  const rate = options.rate ?? 1
  const state = reactive({ playing: true, offset: 0 })
  const startedAt = Date.now()
  vi.spyOn(HTMLElement.prototype, 'offsetWidth', 'get').mockReturnValue(TEXT_WIDTH)
  vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(options.boxWidth ?? 800)
  // happy-dom 不给没写过的内边距默认值
  vi.spyOn(window, 'getComputedStyle').mockReturnValue({ paddingLeft: '0px', paddingRight: '0px' } as CSSStyleDeclaration)
  const style = normalizeDesktopLyricsStyle({ karaoke: options.karaoke ?? 'word', secondary: 'none', layout: 'single' })
  app = createApp(() => h(DesktopLyricsStage, {
    lines: options.lines, firstIndex: 0, style, accent: null, placeholder: 'title', rate,
    playing: state.playing, clockKey: state.offset,
    clock: () => (Date.now() - startedAt) * rate + state.offset,
  }))
  app.mount(document.body.appendChild(document.createElement('div')))
  await nextTick()
  return state
}

/** 走过这段时间，返回期间画了多少帧 */
async function play(ms: number): Promise<number> {
  frames = 0
  await vi.advanceTimersByTimeAsync(ms)
  return frames
}

const filled = () => document.querySelector<HTMLElement>('.karaoke-played')!.style.clipPath
/** 换行时旧行还在淡出，新行排在后面 */
const shown = () => [...document.querySelectorAll('.dl-current .karaoke-unplayed')].at(-1)!.textContent

describe('DesktopLyricsStage', () => {
  beforeEach(() => {
    vi.useFakeTimers()
    vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => setTimeout(() => {
      frames++
      callback(performance.now())
    }, FRAME_MS) as unknown as number)
    vi.stubGlobal('cancelAnimationFrame', (id: number) => clearTimeout(id))
  })
  afterEach(() => {
    app?.unmount()
    app = null
    document.body.innerHTML = ''
    vi.restoreAllMocks()
    vi.unstubAllGlobals()
    vi.useRealTimers()
  })

  it('draws a few frames per second while nothing on the line moves', async () => {
    await show({ lines: [line(0), line(10_000)], karaoke: 'off' })
    await play(1_000)
    expect(await play(8_000)).toBeLessThan(8 * 5)
    expect(shown()).toBe('line 0')
    await play(1_000 + 2 * FRAME_MS)
    expect(shown()).toBe('line 10000')
  })

  it('draws every frame while a word fills and rests between words', async () => {
    await show({ lines: [line(0, [[0, 1_000, 'a'], [4_000, 1_000, 'b']])] })
    expect(await play(1_000)).toBeGreaterThan(50)
    expect(await play(2_900)).toBeLessThan(20)
    const beforeWord = filled()
    expect(await play(600)).toBeGreaterThan(28)
    expect(filled()).not.toBe(beforeWord)
    await play(1_000)
    expect(await play(5_000)).toBeLessThan(30)
  })

  it('shows the next line on time at a higher speed', async () => {
    await show({ lines: [line(0), line(6_000)], karaoke: 'off', rate: 2 })
    await play(3_000 + 2 * FRAME_MS)
    expect(shown()).toBe('line 6000')
  })

  it('keeps scrolling a line that does not fit', async () => {
    await show({ lines: [line(0)], karaoke: 'off', boxWidth: 200 })
    await play(500)
    expect(await play(1_000)).toBeGreaterThan(50)
  })

  it('answers a jump at once while it rests', async () => {
    const state = await show({ lines: [line(0), line(60_000)], karaoke: 'off' })
    await play(2_000)
    state.offset = 58_500
    await play(2 * FRAME_MS)
    expect(shown()).toBe('line 60000')
  })

  it('stops completely after a pause', async () => {
    const state = await show({ lines: [line(0), line(60_000)] })
    state.playing = false
    await play(1_000)
    expect(await play(5_000)).toBe(0)
  })
})
