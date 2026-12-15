// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, h, nextTick, type App } from 'vue'
import CoverPreview from '../CoverPreview.vue'

vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))

const IMAGE_SIZE = 400
/** 舞台底部留白比顶部多 40px，图片中心比舞台中心（384）高 20px */
const CENTER = { x: 512, y: 364 }
let app: App | null = null

beforeEach(() => {
  vi.useFakeTimers()
  // happy-dom 不做布局：舞台铺满 1024×768，图片 400×400
  vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(IMAGE_SIZE)
  vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(IMAGE_SIZE)
  vi.spyOn(HTMLElement.prototype, 'offsetWidth', 'get').mockReturnValue(IMAGE_SIZE)
  vi.spyOn(HTMLElement.prototype, 'offsetHeight', 'get').mockReturnValue(IMAGE_SIZE)
  vi.spyOn(HTMLElement.prototype, 'offsetLeft', 'get').mockReturnValue(CENTER.x - IMAGE_SIZE / 2)
  vi.spyOn(HTMLElement.prototype, 'offsetTop', 'get').mockReturnValue(CENTER.y - IMAGE_SIZE / 2)
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 0, 1024, 768))
})

afterEach(() => {
  app?.unmount()
  app = null
  document.body.innerHTML = ''
  vi.useRealTimers()
})

async function open() {
  app = createApp({ render: () => h(CoverPreview, { open: true, src: 'https://a/big.jpg', placeholder: 'asset://cover.jpg' }) })
  app.mount(document.body.appendChild(document.createElement('div')))
  await nextTick()
}

const stage = () => document.querySelector<HTMLElement>('.cover-preview-stage')!
const image = () => document.querySelector<HTMLElement>('.cover-preview-image')!

/** happy-dom 的事件构造器不带这些字段，统一补上 */
async function fire(type: string, fields: Record<string, unknown>, target: Element = image()) {
  const event = new Event(type, { bubbles: true, cancelable: true })
  const defaults = { clientX: CENTER.x, clientY: CENTER.y, deltaX: 0, deltaY: 0, deltaMode: 0, ctrlKey: false, metaKey: false, shiftKey: false }
  for (const [key, value] of Object.entries({ ...defaults, ...fields })) {
    Object.defineProperty(event, key, { value })
  }
  target.dispatchEvent(event)
  await nextTick()
  return event
}

function transform() {
  const match = /translate\((-?[\d.]+)px, (-?[\d.]+)px\) scale\(([\d.]+)\)/.exec(image().style.transform)!
  return { x: Number(match[1]), y: Number(match[2]), scale: Number(match[3]) }
}

describe('CoverPreview trackpad gestures', () => {
  it('zooms with a macOS pinch, following its cumulative scale', async () => {
    await open()
    await fire('gesturestart', { scale: 1 })
    await fire('gesturechange', { scale: 1.5 })
    const last = await fire('gesturechange', { scale: 2 })
    expect(last.defaultPrevented).toBe(true)
    expect(transform()).toEqual({ x: 0, y: 0, scale: 2 })

    // 下一次捏合从当前倍率继续
    await fire('gesturestart', { scale: 1 })
    await fire('gesturechange', { scale: 1.5 })
    expect(transform().scale).toBeCloseTo(3)
  })

  it('responds at once when a pinch turns back after hitting the limit', async () => {
    await open()
    await fire('gesturestart', { scale: 1 })
    await fire('gesturechange', { scale: 12 })
    expect(transform().scale).toBe(6)
    await fire('gesturechange', { scale: 6 })
    expect(transform().scale).toBeCloseTo(3)
  })

  it('zooms with a Windows touchpad pinch around the pointer', async () => {
    await open()
    for (let i = 0; i < 10; i++) {
      await fire('wheel', { ctrlKey: true, deltaY: -100 * Math.log(1.1), wheelDeltaY: 120, clientX: CENTER.x + 100 })
    }
    const { x, y, scale } = transform()
    expect(scale).toBeCloseTo(1.1 ** 10)
    // 指针下的像素不动
    expect((100 - x) / scale).toBeCloseTo(100)
    expect(y).toBe(0)
  })

  it('pans with two fingers once zoomed in and stays put when fitted', async () => {
    await open()
    await fire('wheel', { deltaX: 3, deltaY: 2 })
    expect(transform()).toEqual({ x: 0, y: 0, scale: 1 })

    await fire('gesturestart', { scale: 1 })
    await fire('gesturechange', { scale: 2 })
    await fire('wheel', { deltaX: 30, deltaY: -20 })
    expect(transform()).toEqual({ x: -30, y: 20, scale: 2 })
    await fire('wheel', { deltaX: 900, deltaY: 0 })
    expect(transform().x).toBe(-200)
  })

  it('follows fingers without the zoom transition, then restores it', async () => {
    await open()
    await fire('gesturestart', { scale: 1 })
    await fire('gesturechange', { scale: 1.2 })
    expect(stage().classList.contains('gesturing')).toBe(true)
    vi.advanceTimersByTime(200)
    await nextTick()
    expect(stage().classList.contains('gesturing')).toBe(false)
  })

  it('keeps the animated zoom for a mouse wheel, over the toolbar too', async () => {
    await open()
    await fire('wheel', { deltaY: -100, wheelDeltaY: 120 })
    const once = transform().scale
    expect(once).toBeGreaterThan(1)
    expect(stage().classList.contains('gesturing')).toBe(false)
    await fire('wheel', { deltaY: -100, wheelDeltaY: 120 }, document.querySelector('.cover-preview-toolbar')!)
    expect(transform().scale).toBeGreaterThan(once)
  })
})
