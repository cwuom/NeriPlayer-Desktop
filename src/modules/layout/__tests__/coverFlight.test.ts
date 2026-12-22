// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import {
  CoverFlight, flightTransform, radiusInPixels, sameRect, snapshotCover, type CoverSnapshot,
} from '../coverFlight'

/** happy-dom 没有动画：记下每一段，由测试决定什么时候放完 */
interface FakeAnimation { keyframes: Keyframe[]; finish: () => void; cancel: () => void; pause: () => void; finished: Promise<void> }
let animations: FakeAnimation[] = []

function fakeAnimate(keyframes: Keyframe[]): FakeAnimation {
  let finish = () => {}
  let cancel = () => {}
  const finished = new Promise<void>((resolve, reject) => { finish = resolve; cancel = () => reject(new Error('cancelled')) })
  finished.catch(() => undefined)
  const animation = { keyframes, finish, cancel, pause: () => {}, finished }
  animations.push(animation)
  return animation
}

/** 一段动画放完后可能紧接着开始下一段（落稳后的淡出），一直放到没有新的为止 */
async function playOut() {
  for (let count = -1; count !== animations.length;) {
    count = animations.length
    animations.forEach(animation => animation.finish())
    await new Promise(resolve => setTimeout(resolve, 20))
  }
}

function cover(rect: Partial<DOMRect> = {}, withImage = true): HTMLElement {
  const element = document.createElement('div')
  const box = { left: 10, top: 200, width: 50, height: 50, ...rect }
  element.getBoundingClientRect = () => box as DOMRect
  Object.defineProperties(element, {
    offsetLeft: { value: box.left }, offsetTop: { value: box.top },
    offsetWidth: { value: box.width }, offsetHeight: { value: box.height },
  })
  if (withImage) {
    const image = document.createElement('img')
    image.src = 'https://img.test/a.jpg'
    Object.defineProperties(image, { complete: { value: true }, naturalWidth: { value: 300 } })
    element.append(image)
  }
  document.body.append(element)
  return element
}

const layers = () => document.querySelectorAll('.cover-flight').length
const snapshot = (): CoverSnapshot => snapshotCover(cover())!

let reducedMotion = false
beforeEach(() => {
  animations = []
  reducedMotion = false
  document.documentElement.className = ''
  document.body.innerHTML = ''
  vi.stubGlobal('matchMedia', () => ({ matches: reducedMotion }))
  HTMLElement.prototype.animate = fakeAnimate as unknown as typeof HTMLElement.prototype.animate
})
afterEach(async () => {
  await playOut()
  vi.unstubAllGlobals()
})

describe('geometry', () => {
  it('expresses the start of a flight relative to its destination', () => {
    expect(flightTransform({ left: 10, top: 700, width: 50, height: 50 }, { left: 110, top: 100, width: 200, height: 100 }))
      .toBe('translate3d(-100px, 600px, 0) scale(0.25, 0.5)')
  })

  it.each([
    ['24px', 24], ['50%', 100], ['20%', 40], ['calc(20% + 10px)', 50], ['calc(20% - 10px)', 30],
    ['999px', 50], ['12px 40px', 12], ['', 0],
  ])('reads a corner radius of %s in pixels', (value, expected) => {
    expect(radiusInPixels(value, { left: 0, top: 0, width: 200, height: expected === 50 && value === '999px' ? 100 : 200 })).toBe(expected)
  })

  it('treats sub-pixel differences as the same place', () => {
    const rect = { left: 10, top: 10, width: 100, height: 100 }
    expect(sameRect(rect, { ...rect, left: 10.4 })).toBe(true)
    expect(sameRect(rect, { ...rect, width: 102 })).toBe(false)
  })
})

describe('CoverFlight', () => {
  it('needs a loaded cover to take off', () => {
    expect(snapshotCover(null)).toBeNull()
    expect(snapshotCover(cover({}, false))).toBeNull()
    expect(snapshotCover(cover({ width: 0 }))).toBeNull()
    expect(CoverFlight.launch(null)).toBeNull()
  })

  it('stays on the ground when motion is turned off', () => {
    reducedMotion = true
    expect(CoverFlight.launch(snapshot())).toBeNull()
    reducedMotion = false
    document.documentElement.classList.add('nvidia-compat')
    expect(CoverFlight.launch(snapshot())).toBeNull()
    expect(layers()).toBe(0)
  })

  it('hides the real cover on the way and hands over once it arrives', async () => {
    const target = cover({ left: 100, top: 100, width: 300, height: 300 })
    const flight = CoverFlight.launch(snapshot())!
    const landed = flight.land(target)
    expect(target.dataset.coverLanding).toBe('')
    expect(layers()).toBe(1)
    await playOut()
    await landed
    expect(flight.finished).toBe(true)
    expect(target.dataset.coverLanding).toBeUndefined()
    expect(layers()).toBe(0)
  })

  it('does not restart when it is already heading for the same place', async () => {
    const target = cover({ left: 100, top: 100, width: 300, height: 300 })
    const flight = CoverFlight.launch(snapshot())!
    void flight.flyTo({ left: 100, top: 100, width: 300, height: 300 }, '24px')
    const started = animations.length
    void flight.land(target)
    expect(animations).toHaveLength(started)
  })

  it('changes course mid-flight without showing the abandoned target twice', async () => {
    const first = cover({ left: 100, top: 100, width: 300, height: 300 })
    const second = cover({ left: 10, top: 700, width: 50, height: 50 })
    const flight = CoverFlight.launch(snapshot())!
    void flight.land(first)
    void flight.land(second)
    expect(first.dataset.coverLanding).toBeUndefined()
    expect(second.dataset.coverLanding).toBe('')
    await playOut()
    expect(layers()).toBe(0)
  })

  it('continues from the corner shown on screen when it changes course', () => {
    const flight = CoverFlight.launch({ ...snapshot(), borderRadius: '8px' })!
    const layer = document.querySelector<HTMLElement>('.cover-flight')!
    const images = () => [...layer.querySelectorAll('img')]
    const corners = () => images().map(image => image.style.borderRadius)
    layer.getBoundingClientRect = () => ({ left: 10, top: 200, width: 50, height: 50 }) as DOMRect
    void flight.flyTo({ left: 100, top: 100, width: 200, height: 200 }, '24px')
    // 下面那张保持起飞时的圆角，上面那张是终点的圆角，淡入后盖住下面
    expect(corners()).toEqual(['32px', '24px'])
    expect(images()[1].style.opacity).toBe('1')

    // 飞到一半：副本画成 100 像素宽，两张图各占一半相当于 28px，画面上看到的是 14px
    layer.getBoundingClientRect = () => ({ left: 50, top: 150, width: 100, height: 100 }) as DOMRect
    images()[1].style.opacity = '0.5'
    expect(flight.snapshot().borderRadius).toBe('14px')
    void flight.flyTo({ left: 10, top: 200, width: 50, height: 50 }, '8px')
    // 往回缩时起点的圆角更小，由上面那张淡出，露出下面终点的圆角
    expect(corners()).toEqual(['8px', '7px'])
    expect(images()[1].style.opacity).toBe('0')
  })

  it('removes the copy at once when it is replaced while settling', async () => {
    const flight = CoverFlight.launch(snapshot())!
    void flight.land(cover({ left: 100, top: 100, width: 300, height: 300 }))
    animations.forEach(animation => animation.finish())
    await new Promise(resolve => setTimeout(resolve, 5))
    expect(flight.finished).toBe(true)
    expect(layers()).toBe(1)
    flight.dispose()
    expect(layers()).toBe(0)
  })
})
