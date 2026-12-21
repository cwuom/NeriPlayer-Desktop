// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, h, nextTick, reactive, type App } from 'vue'
import CoverBlurBackground from '../background/CoverBlurBackground.vue'

class FakeImage {
  static last: FakeImage
  onload: (() => void) | null = null
  onerror: (() => void) | null = null
  src = ''
  constructor() { FakeImage.last = this }
}

let app: App | null = null
let frames: FrameRequestCallback[] = []
const props = reactive({ coverUrl: '', blurAmount: 20, darkenAlpha: 0.2 })
const layer = (name: string) => document.querySelector<HTMLImageElement>(`.cover-blur-img.${name}`)
const runFrames = () => frames.splice(0).forEach(callback => callback(0))

async function show(url: string) {
  props.coverUrl = url
  await nextTick()
}

beforeEach(() => {
  vi.useFakeTimers()
  frames = []
  vi.stubGlobal('Image', FakeImage)
  vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => frames.push(callback))
  props.coverUrl = 'https://x.test/a.jpg'
  app = createApp({ render: () => h(CoverBlurBackground, props) })
  app.mount(document.body.appendChild(document.createElement('div')))
})
afterEach(() => {
  app?.unmount()
  app = null
  document.body.innerHTML = ''
  vi.unstubAllGlobals()
  vi.useRealTimers()
})

describe('CoverBlurBackground', () => {
  it('drops the incoming cover when playback returns to the first song halfway through the fade', async () => {
    await show('https://x.test/b.jpg')
    FakeImage.last.onload!()
    runFrames()
    await nextTick()
    expect(layer('back')?.classList.contains('visible')).toBe(true)

    await show('https://x.test/a.jpg')
    expect(layer('front')?.src).toBe('https://x.test/a.jpg')
    expect(layer('back')).toBeNull()
  })

  it('ignores a fade that was scheduled for a cover already left behind', async () => {
    await show('https://x.test/b.jpg')
    FakeImage.last.onload!()
    await show('https://x.test/a.jpg')
    runFrames()
    vi.runAllTimers()
    await nextTick()
    expect(layer('front')?.src).toBe('https://x.test/a.jpg')
    expect(layer('back')).toBeNull()
  })
})
