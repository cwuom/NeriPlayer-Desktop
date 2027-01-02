import { describe, expect, it } from 'vitest'
import { createFrameBudget } from '../motion/frameBudget'

/** 某个刷新率的屏幕上跑两秒，数实际画了几次 */
function drawsPerSecond(refreshRate: number, fps: number) {
  const budget = createFrameBudget()
  let draws = 0
  for (let frame = 0; frame < refreshRate * 2; frame++) {
    const now = 1000 + frame * 1000 / refreshRate
    if (!budget.isDue(now)) continue
    budget.spend(now, 1000 / fps)
    draws += 1
  }
  return draws / 2
}

describe('createFrameBudget', () => {
  it.each([75, 120, 144, 165, 240, 320])('draws about 60 times a second on a %i Hz screen', refreshRate => {
    expect(drawsPerSecond(refreshRate, 60)).toBeGreaterThanOrEqual(58)
    expect(drawsPerSecond(refreshRate, 60)).toBeLessThanOrEqual(62)
  })

  it('draws every frame of a 60 Hz screen', () => {
    expect(drawsPerSecond(60, 60)).toBe(60)
  })

  it('draws again at once after a reset', () => {
    const budget = createFrameBudget()
    budget.spend(1000, 100)
    expect(budget.isDue(1010)).toBe(false)
    budget.reset()
    expect(budget.isDue(1010)).toBe(true)
  })
})
