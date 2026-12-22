// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, defineComponent, h, ref, type App } from 'vue'
import { useSheetResize } from '../sheet/useSheetResize'

interface FakeAnimation { frames: Array<Record<string, string>>; cancel: () => void; onfinish: (() => void) | null }

let app: App | null = null
let sheet: HTMLElement
let content: HTMLElement
let resize: ReturnType<typeof useSheetResize>
let notifyResize: () => void
let animations: FakeAnimation[]
/** 面板不受动画影响时的高度，以及动画进行中画面上的高度 */
let natural = 0
let painted: number | null = null
let reducedMotion = false

beforeEach(() => {
  animations = []
  natural = 600
  painted = null
  reducedMotion = false
  vi.stubGlobal('ResizeObserver', class {
    constructor(callback: () => void) { notifyResize = callback }
    observe() {}
    disconnect() {}
  })
  vi.spyOn(window, 'matchMedia').mockImplementation(() => ({ matches: reducedMotion }) as MediaQueryList)
  sheet = document.createElement('div')
  content = sheet.appendChild(document.createElement('div'))
  Object.defineProperty(sheet, 'offsetWidth', { get: () => 340 })
  Object.defineProperty(sheet, 'offsetHeight', { get: () => painted ?? natural })
  Object.defineProperty(content, 'offsetWidth', { get: () => 320 })
  Object.defineProperty(content, 'offsetHeight', { get: () => natural - 20 })
  sheet.animate = ((frames: FakeAnimation['frames']) => {
    const animation: FakeAnimation = { frames, cancel: () => { painted = null }, onfinish: null }
    animations.push(animation)
    return animation
  }) as unknown as HTMLElement['animate']
  app = createApp(defineComponent(() => {
    resize = useSheetResize(ref(sheet))
    return () => h('div')
  }))
  app.mount(document.createElement('div'))
})
afterEach(() => {
  app?.unmount()
  app = null
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

const heights = () => animations.map(({ frames }) => frames.map(frame => frame.height))

function openWhileLoading() {
  resize.beforeSwitch()
  natural = 150
  resize.afterSwitch(content)
}

describe('useSheetResize', () => {
  it('grows on from the size on screen when the content arrives mid-way', () => {
    openWhileLoading()
    expect(heights()).toEqual([['600px', '150px']])
    painted = 480
    natural = 370
    notifyResize()
    expect(heights()).toEqual([['600px', '150px'], ['480px', '370px']])
  })

  it('also animates content that arrives after the sheet has settled', () => {
    openWhileLoading()
    animations[0]!.onfinish!()
    natural = 370
    notifyResize()
    expect(heights()).toEqual([['600px', '150px'], ['150px', '370px']])
  })

  it('follows at once when the user unfolds something', () => {
    openWhileLoading()
    animations[0]!.onfinish!()
    resize.touched()
    natural = 370
    notifyResize()
    expect(animations).toHaveLength(1)
  })

  it('ignores a resize that leaves the height alone and skips motion on request', () => {
    openWhileLoading()
    painted = 480
    notifyResize()
    expect(animations).toHaveLength(1)

    reducedMotion = true
    resize.beforeSwitch()
    natural = 370
    resize.afterSwitch(content)
    expect(animations).toHaveLength(1)
  })

  it('lays the content out at its final width only while the sheet moves', () => {
    openWhileLoading()
    expect(content.style.width).toBe('320px')
    animations[0]!.onfinish!()
    expect(content.style.width).toBe('')
  })
})
