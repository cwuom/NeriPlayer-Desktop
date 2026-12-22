// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

interface FakeMotion {
  keyframes: Keyframe[]
  playState: string
  finish: () => Promise<void>
}
let motions: FakeMotion[]
let reducedMotion = false
let slide: typeof import('../pageSlide')

function page(top = 0) {
  const element = document.body.appendChild(document.createElement('div'))
  element.getBoundingClientRect = () => ({ top }) as DOMRect
  element.animate = ((keyframes: Keyframe[]) => {
    let resolve = () => {}
    let reject = () => {}
    const finished = new Promise<void>((onDone, onCancel) => { resolve = onDone; reject = () => onCancel(new Error('cancelled')) })
    finished.catch(() => undefined)
    const motion = {
      keyframes, finished, playState: 'running',
      pause() { motion.playState = 'paused' },
      play() { motion.playState = 'running' },
      cancel() { motion.playState = 'idle'; reject() },
      async finish() { motion.playState = 'finished'; resolve(); await finished },
    }
    motions.push(motion)
    return motion
  }) as unknown as typeof element.animate
  return element
}

const path = (motion: FakeMotion) => motion.keyframes.map(frame => frame.transform)

beforeEach(async () => {
  vi.useFakeTimers()
  vi.resetModules()
  motions = []
  reducedMotion = false
  vi.stubGlobal('matchMedia', () => ({ matches: reducedMotion }))
  slide = await import('../pageSlide')
})

afterEach(() => {
  vi.useRealTimers()
  vi.unstubAllGlobals()
  document.body.replaceChildren()
})

describe('now playing slide', () => {
  it('waits at the bottom edge until the page has been painted, then slides up', async () => {
    const done = vi.fn()
    slide.slidePageIn(page(), done)
    expect(path(motions[0])).toEqual(['translateY(100%)', 'none'])
    expect(motions[0].playState).toBe('paused')
    vi.advanceTimersByTime(40)
    expect(motions[0].playState).toBe('running')
    expect(done).not.toHaveBeenCalled()
    await motions[0].finish()
    expect(done).toHaveBeenCalledOnce()
    expect(motions[0].playState).toBe('idle')
  })

  it('switches at once when motion is reduced', () => {
    reducedMotion = true
    const done = vi.fn()
    slide.slidePageIn(page(), done)
    slide.slidePageOut(page(), done)
    expect(motions).toHaveLength(0)
    expect(done).toHaveBeenCalledTimes(2)
  })

  it('goes back from where it is when closed halfway up', async () => {
    const element = page(320)
    const entered = vi.fn()
    const left = vi.fn()
    slide.slidePageIn(element, entered)
    slide.slidePageOut(element, left)
    expect(path(motions[1])).toEqual(['translateY(320px)', 'translateY(100%)'])
    // 被取消的上滑不能在画完之后又放起来
    vi.advanceTimersByTime(40)
    expect(motions.map(motion => motion.playState)).toEqual(['idle', 'running'])
    await motions[1].finish()
    expect(entered).not.toHaveBeenCalled()
    expect(left).toHaveBeenCalledOnce()
  })

  it('continues from the closing page when opened again', () => {
    const closing = page(410)
    slide.slidePageOut(closing, vi.fn())
    slide.keepPagePosition()
    closing.remove()
    slide.slidePageIn(page(), vi.fn())
    expect(path(motions[1])).toEqual(['translateY(410px)', 'none'])
    slide.keepPagePosition()
  })

  it('starts from the bottom again once the closed page is gone', () => {
    const closed = page(410)
    slide.slidePageOut(closed, vi.fn())
    closed.remove()
    slide.keepPagePosition()
    slide.slidePageIn(page(), vi.fn())
    expect(path(motions[1])[0]).toBe('translateY(100%)')
  })
})
