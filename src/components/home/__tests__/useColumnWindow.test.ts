import { describe, expect, it } from 'vitest'
import { columnsToRender } from '../useColumnWindow'

describe('columns of a sideways list', () => {
  const row = { scrollLeft: 0, clientWidth: 400, scrollWidth: 4_000 }

  it('covers what is visible and the next screen', () => {
    expect(columnsToRender(row, 10)).toBe(3)
    expect(columnsToRender({ ...row, scrollLeft: 400 }, 10)).toBe(4)
    expect(columnsToRender({ ...row, clientWidth: 800 }, 10)).toBe(5)
  })

  it('never asks for more than there is', () => {
    expect(columnsToRender({ ...row, scrollLeft: 3_600 }, 10)).toBe(10)
    expect(columnsToRender(row, 0)).toBe(0)
  })

  it('waits while the list is hidden', () => {
    expect(columnsToRender({ scrollLeft: 0, clientWidth: 0, scrollWidth: 0 }, 10)).toBe(0)
  })
})
