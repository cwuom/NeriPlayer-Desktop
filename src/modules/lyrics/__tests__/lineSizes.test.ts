import { describe, expect, it } from 'vitest'
import { LineSizes } from '@/modules/lyrics/lineSizes'

describe('LineSizes', () => {
  it('estimates only the lines that were never measured', () => {
    const measured = {}
    const unseen = {}
    const sizes = new LineSizes<object>()
    sizes.set(measured, [600, 90])

    sizes.estimate([measured, unseen], [600, 500])

    expect(sizes.get(measured)).toEqual([600, 90])
    expect(sizes.get(unseen)).toEqual([600, 100])
  })

  it('keeps the last height when a line that is off the page reports nothing', () => {
    const line = {}
    const sizes = new LineSizes<object>()
    sizes.estimate([line], [600, 500])
    sizes.set(line, [0, 0])
    expect(sizes.get(line)).toEqual([600, 100])

    sizes.set(line, [600, 72])
    expect(sizes.get(line)).toEqual([600, 72])
  })

  it('records nothing until the lyrics area itself has a height', () => {
    const line = {}
    const sizes = new LineSizes<object>()
    sizes.estimate([line], [0, 0])
    expect(sizes.has(line)).toBe(false)
  })
})
