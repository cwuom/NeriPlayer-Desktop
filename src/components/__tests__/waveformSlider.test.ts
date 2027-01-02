// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, h, type App } from 'vue'
import WaveformSlider from '../WaveformSlider.vue'

const HIGH_REFRESH = 320
let frames: FrameRequestCallback[] = []
let now = 1000
let app: App
let slider: HTMLElement

beforeEach(() => {
  frames = []
  now = 1000
  vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => frames.push(callback))
  vi.stubGlobal('cancelAnimationFrame', () => {})
  app = createApp({ render: () => h(WaveformSlider, { progress: 0.5, isPlaying: true }) })
  const host = document.body.appendChild(document.createElement('div'))
  app.mount(host)
  slider = host.querySelector<HTMLElement>('.waveform-container')!
  slider.setPointerCapture = () => {}
  slider.releasePointerCapture = () => {}
  slider.getBoundingClientRect = () => ({ left: 0, width: 500 }) as DOMRect
})

afterEach(() => {
  app.unmount()
  document.body.innerHTML = ''
  vi.unstubAllGlobals()
})

/** 跑一段时间，数波形画了几次不同的样子 */
function shapes(seconds: number, beforeFrame: (frame: number) => void = () => {}) {
  const path = slider.querySelector('.wave-active')!
  let drawn = 0
  let last = path.getAttribute('d')
  for (let frame = 0; frame < seconds * HIGH_REFRESH; frame++) {
    beforeFrame(frame)
    now += 1000 / HIGH_REFRESH
    for (const callback of frames.splice(0)) callback(now)
    if (path.getAttribute('d') === last) continue
    last = path.getAttribute('d')
    drawn += 1
  }
  return drawn
}

const point = (type: string, x: number) => slider.dispatchEvent(new MouseEvent(type, { clientX: x, bubbles: true }))

describe('WaveformSlider', () => {
  it('moves the wave 60 times a second on a fast screen', () => {
    shapes(1)
    const drawn = shapes(2) / 2
    expect(drawn).toBeGreaterThanOrEqual(58)
    expect(drawn).toBeLessThanOrEqual(62)
  })

  it('follows the pointer in every frame, and keeps moving after it is let go', () => {
    shapes(1)
    point('pointerdown', 100)
    // 波形会在半秒里压平，之后只在进度变化时重画，所以只数前 0.4 秒
    const moves = shapes(0.4, frame => point('pointermove', 100 + frame))
    expect(moves).toBeGreaterThanOrEqual(HIGH_REFRESH * 0.4 - 1)
    point('pointerup', 260)
    expect(shapes(0.1)).toBeGreaterThanOrEqual(5)
  })
})
