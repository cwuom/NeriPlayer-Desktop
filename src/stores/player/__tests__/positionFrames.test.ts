import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createPositionFrames, easePosition } from '../positionFrames'

describe('createPositionFrames', () => {
  const frame = vi.fn()
  beforeEach(() => {
    vi.useFakeTimers()
    frame.mockReset()
    vi.stubGlobal('requestAnimationFrame', frame)
  })
  afterEach(() => {
    vi.useRealTimers()
    vi.unstubAllGlobals()
  })

  const tick = () => {}

  it('asks for the next frame while nobody has said when it changes', () => {
    const frames = createPositionFrames()
    frames.next(tick, 1000, 1)
    expect(frame).toHaveBeenCalledExactlyOnceWith(tick)
    expect(frames.sleeping()).toBe(false)
  })

  it('sleeps until just before the earliest change', () => {
    const frames = createPositionFrames()
    frames.addView(() => 1180)
    frames.addView(() => 1120)
    frames.next(tick, 1000, 1)
    expect(frames.sleeping()).toBe(true)
    vi.advanceTimersByTime(115)
    expect(frame).not.toHaveBeenCalled()
    vi.advanceTimersByTime(1)
    expect(frame).toHaveBeenCalledExactlyOnceWith(tick)
    expect(frames.sleeping()).toBe(false)
  })

  it('counts playback speed and never sleeps longer than a quarter of a second', () => {
    const frames = createPositionFrames()
    frames.addView(() => 1200)
    frames.next(tick, 1000, 2)
    vi.advanceTimersByTime(96)
    expect(frame).toHaveBeenCalledTimes(1)
    frames.next(tick, 0, 1)
    vi.advanceTimersByTime(250)
    expect(frame).toHaveBeenCalledTimes(2)
  })

  it.each([
    ['the change is less than two frames away', 1030, 1],
    ['a view needs every frame', 1000, 1],
    ['a view cannot tell', Number.NaN, 1],
    ['the clock does not move', 2000, 0],
  ])('does not sleep when %s', (_reason, nextChange, speed) => {
    const frames = createPositionFrames()
    frames.addView(() => nextChange)
    frames.next(tick, 1000, speed)
    expect(frames.sleeping()).toBe(false)
    expect(frame).toHaveBeenCalledTimes(1)
  })

  it('wakes once when a view arrives or leaves', () => {
    const frames = createPositionFrames()
    const release = frames.addView(() => 9999)
    frames.next(tick, 1000, 1)
    release()
    frames.wake()
    vi.advanceTimersByTime(1000)
    expect(frame).toHaveBeenCalledTimes(1)
  })
})

describe('easePosition', () => {
  it('moves at playback speed when the prediction agrees', () => {
    expect(easePosition(1000, 1032, 16, 2, false)).toEqual({ positionMs: 1032, settled: true })
  })

  it('stops instead of going back when far ahead', () => {
    expect(easePosition(5000, 4000, 16, 1, false)).toEqual({ positionMs: 5000, settled: false })
  })

  it('starts catching up one frame at a time after a sleep, and at once after a long pause of the page', () => {
    const slept = easePosition(1000, 2200, 200, 1, true)
    expect(slept.settled).toBe(false)
    expect(slept.positionMs).toBeCloseTo(1200 + 1000 * (1000 / 60) / 300, 6)
    expect(easePosition(1000, 6000, 4000, 1, true).positionMs).toBe(6000)
  })
})
