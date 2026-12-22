// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import {
  CoverFlight, flightTransform, predictHeroCover, radiusInPixels, sameRect, snapshotCover, type CoverSnapshot,
} from '../coverFlight'
import { departCover, enterPage, leavePage } from '../pageCoverFlight'

/** happy-dom 没有动画：记下每一段，由测试决定什么时候放完 */
interface FakeAnimation { keyframes: Keyframe[]; finish: () => void; cancel: () => void; finished: Promise<void> }
let animations: FakeAnimation[] = []

function fakeAnimate(keyframes: Keyframe[]): FakeAnimation {
  let finish = () => {}
  let cancel = () => {}
  const finished = new Promise<void>((resolve, reject) => { finish = resolve; cancel = () => reject(new Error('cancelled')) })
  finished.catch(() => undefined)
  const animation = { keyframes, finish, cancel, finished }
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
  it('predicts where the detail page puts its cover', () => {
    const content = { left: 228, top: 0, width: 1052, height: 800 }
    const rect = predictHeroCover(content, 1280, 68)
    expect(rect.left).toBeCloseTo(228 + 1280 * 0.032)
    expect(rect.top).toBe(88)
    expect(rect.width).toBeCloseTo((1052 - 1280 * 0.064) * 0.2)
    expect(rect.height).toBe(rect.width)
  })

  it('limits the predicted size and centres it in very wide windows', () => {
    const rect = predictHeroCover({ left: 0, top: 0, width: 2400, height: 1200 }, 2600, 48)
    expect(rect.width).toBe(232)
    expect(rect.left).toBe(44 + (2400 - 88 - 1480) / 2)
    expect(predictHeroCover({ left: 0, top: 0, width: 400, height: 600 }, 400, 48).width).toBe(156)
  })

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
    const corner = () => animations[animations.length - 1].keyframes[0].borderRadius
    layer.getBoundingClientRect = () => ({ left: 10, top: 200, width: 50, height: 50 }) as DOMRect
    void flight.flyTo({ left: 100, top: 100, width: 200, height: 200 }, '24px')
    expect(corner()).toBe('32px')

    // 飞到一半：副本画成 100 像素宽，圆角动画走到 28px，画面上看到的是 14px
    layer.getBoundingClientRect = () => ({ left: 50, top: 150, width: 100, height: 100 }) as DOMRect
    layer.style.borderRadius = '28px'
    expect(flight.snapshot().borderRadius).toBe('14px')
    void flight.flyTo({ left: 10, top: 200, width: 50, height: 50 }, '8px')
    expect(corner()).toBe('7px')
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

describe('page cover flight', () => {
  function page(...children: HTMLElement[]): HTMLElement {
    const content = document.querySelector('main.content') ?? document.body.appendChild(document.createElement('main'))
    content.className = 'content'
    content.getBoundingClientRect = () => ({ left: 228, top: 0, width: 1052, height: 800 }) as DOMRect
    const element = document.createElement('section')
    element.append(...children)
    content.replaceChildren(element)
    return element
  }
  function hero(withImage = true) {
    const element = cover({ left: 260, top: 88, width: 190, height: 190 }, withImage)
    element.classList.add('hero-cover')
    return element
  }
  const content = () => document.querySelector<HTMLElement>('main.content')

  it('flies from the card to the detail cover and back to the same card', async () => {
    const card = cover({ left: 300, top: 300, width: 140, height: 140 })
    const home = page(card)
    departCover(card, '/', '/playlist/1')
    expect(card.dataset.coverLanding).toBe('')
    expect(layers()).toBe(1)

    leavePage(content(), '/', '/playlist/1')
    const detailCover = hero()
    enterPage(page(detailCover), '/playlist/1')
    expect(detailCover.dataset.coverLanding).toBe('')
    await playOut()
    expect(detailCover.dataset.coverLanding).toBeUndefined()
    expect(layers()).toBe(0)

    leavePage(content(), '/playlist/1', '/')
    expect(layers()).toBe(1)
    content()!.replaceChildren(home)
    enterPage(home, '/')
    expect(card.dataset.coverLanding).toBe('')
    await playOut()
    expect(card.dataset.coverLanding).toBeUndefined()
    expect(layers()).toBe(0)
  })

  it('leaves the original in place for covers that stay on screen', async () => {
    page()
    const sidebarCover = cover()
    departCover(sidebarCover, '/', '/playlist/2', true)
    expect(sidebarCover.dataset.coverLanding).toBeUndefined()
    enterPage(page(), '/elsewhere')
    await playOut()
    expect(layers()).toBe(0)
  })

  it('fades out when the detail page fails to load', async () => {
    const card = cover()
    page(card)
    departCover(card, '/', '/playlist/3')
    const failed = document.createElement('div')
    failed.className = 'state-center'
    failed.innerHTML = '<button class="retry-btn"></button>'
    enterPage(page(failed), '/playlist/3')
    await playOut()
    expect(layers()).toBe(0)
  })

  it('lets go of the copy when the user scrolls before it has landed', async () => {
    const card = cover()
    page(card)
    departCover(card, '/', '/playlist/10')
    const detailCover = hero()
    enterPage(page(detailCover), '/playlist/10')
    expect(detailCover.dataset.coverLanding).toBe('')

    window.dispatchEvent(new WheelEvent('wheel', { deltaX: 30, deltaY: 0 }))
    expect(detailCover.dataset.coverLanding).toBe('')

    window.dispatchEvent(new WheelEvent('wheel', { deltaY: 40 }))
    expect(detailCover.dataset.coverLanding).toBeUndefined()
    await playOut()
    expect(detailCover.dataset.coverLanding).toBeUndefined()
    expect(layers()).toBe(0)
  })

  it('does not land any more once scrolled away while the detail page is loading', async () => {
    const card = cover()
    page(card)
    departCover(card, '/', '/playlist/11')
    const loading = page()
    enterPage(loading, '/playlist/11')
    window.dispatchEvent(new WheelEvent('wheel', { deltaY: 40 }))
    const detailCover = hero()
    loading.append(detailCover)
    await playOut()
    expect(detailCover.dataset.coverLanding).toBeUndefined()
    expect(layers()).toBe(0)
  })

  it('drops the copy when leaving for another page mid-flight', async () => {
    const card = cover()
    page(card)
    departCover(card, '/', '/playlist/4')
    expect(layers()).toBe(1)
    leavePage(content(), '/playlist/4', '/settings')
    enterPage(page(), '/settings')
    await playOut()
    expect(layers()).toBe(0)
  })

  async function openPlaylist(card: HTMLElement, path: string) {
    const home = page(card)
    departCover(card, '/', path)
    const detailCover = hero()
    enterPage(page(detailCover), path)
    await playOut()
    return { home, detailCover }
  }

  it('fades out instead of flying to a card that is no longer visible', async () => {
    const card = cover({ left: 300, top: 5000, width: 140, height: 140 })
    const { home } = await openPlaylist(card, '/playlist/6')
    leavePage(content(), '/playlist/6', '/')
    expect(layers()).toBe(1)
    content()!.replaceChildren(home)
    enterPage(home, '/')
    expect(card.dataset.coverLanding).toBeUndefined()
    await playOut()
    expect(layers()).toBe(0)
  })

  it('does not take off from a detail cover that scrolled away', async () => {
    const card = cover()
    const { detailCover } = await openPlaylist(card, '/playlist/7')
    detailCover.getBoundingClientRect = () => ({ left: 260, top: -400, width: 190, height: 190 }) as DOMRect
    leavePage(content(), '/playlist/7', '/')
    expect(layers()).toBe(0)
    leavePage(null, '/playlist/7', '/')
    expect(detailCover.dataset.coverLanding).toBeUndefined()
  })

  it('gives up when the detail page turns out to have no cover', async () => {
    const card = cover()
    page(card)
    departCover(card, '/', '/playlist/8')
    enterPage(page(hero(false)), '/playlist/8')
    await playOut()
    expect(layers()).toBe(1)
    await vi.waitFor(() => {
      animations.forEach(animation => animation.finish())
      expect(layers()).toBe(0)
    }, 2000)
  })

  it('needs a content area to know where the detail page will be', async () => {
    departCover(cover(), '/', '/playlist/9')
    departCover(null, '/', '/playlist/9')
    await playOut()
    expect(layers()).toBe(0)
  })

  it('ignores covers that have no picture yet', () => {
    const card = cover({}, false)
    page(card)
    departCover(card, '/', '/playlist/5')
    expect(layers()).toBe(0)
    enterPage(page(), '/playlist/5')
    expect(animations).toHaveLength(0)
  })
})
