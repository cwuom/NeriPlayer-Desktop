// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { keepRowLive } from '../useScrollRow'

describe('a row that may scroll', () => {
  let row: HTMLElement
  let stop: () => void
  const isLive = () => row.dataset.live !== undefined
  const point = (type: string) => row.dispatchEvent(new Event(type))

  beforeEach(() => {
    vi.useFakeTimers()
    row = document.createElement('div')
    stop = keepRowLive(row)
  })
  afterEach(() => {
    stop()
    vi.useRealTimers()
  })

  it('starts at rest and wakes under the pointer', () => {
    expect(isLive()).toBe(false)
    point('pointerenter')
    vi.advanceTimersByTime(5_000)
    expect(isLive()).toBe(true)
    point('pointerleave')
    expect(isLive()).toBe(false)
  })

  const scrollFor = (ms: number) => {
    for (let passed = 0; passed < ms; passed += 100) {
      point('scroll')
      vi.advanceTimersByTime(100)
    }
  }

  it('lets a fling run out after the pointer has left', () => {
    point('pointerenter')
    point('scroll')
    point('pointerleave')
    scrollFor(1_000)
    expect(isLive()).toBe(true)
    vi.advanceTimersByTime(250)
    expect(isLive()).toBe(false)
  })

  it('is ready before a button next to it is pressed', () => {
    stop()
    const area = document.createElement('section')
    area.append(document.createElement('button'), row)
    stop = keepRowLive(row, area)
    area.dispatchEvent(new Event('pointerenter'))
    expect(isLive()).toBe(true)
    area.dispatchEvent(new Event('pointerleave'))
    expect(isLive()).toBe(false)
    area.dispatchEvent(new Event('focusin'))
    expect(isLive()).toBe(true)
  })

  it('stays at rest when something else scrolls it', () => {
    scrollFor(300)
    vi.advanceTimersByTime(250)
    expect(isLive()).toBe(false)
  })
})
