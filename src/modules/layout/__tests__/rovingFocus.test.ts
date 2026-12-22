// @vitest-environment happy-dom
import { afterEach, describe, expect, it } from 'vitest'
import { ensureRovingTabStop, moveRovingFocus, nextRovingIndex, syncRovingTabStop } from '../rovingFocus'

afterEach(() => { document.body.innerHTML = '' })

describe('nextRovingIndex', () => {
  it('moves along the main axis and stops at both ends', () => {
    expect(nextRovingIndex('ArrowDown', 0, 3, { axis: 'vertical' })).toBe(1)
    expect(nextRovingIndex('ArrowDown', 2, 3, { axis: 'vertical' })).toBe(2)
    expect(nextRovingIndex('ArrowUp', 0, 3, { axis: 'vertical' })).toBe(0)
    expect(nextRovingIndex('ArrowRight', 1, 3, { axis: 'horizontal' })).toBe(2)
    expect(nextRovingIndex('Home', 2, 3, { axis: 'vertical' })).toBe(0)
    expect(nextRovingIndex('End', 0, 3, { axis: 'horizontal' })).toBe(2)
  })

  it('jumps a whole column only when the target exists', () => {
    const grid = { axis: 'vertical', stride: 4 } as const
    expect(nextRovingIndex('ArrowRight', 1, 8, grid)).toBe(5)
    expect(nextRovingIndex('ArrowRight', 3, 6, grid)).toBe(3)
    expect(nextRovingIndex('ArrowLeft', 5, 8, grid)).toBe(1)
    expect(nextRovingIndex('ArrowLeft', 1, 8, grid)).toBe(1)
  })

  it('leaves other keys to the global shortcuts', () => {
    expect(nextRovingIndex('ArrowRight', 0, 3, { axis: 'vertical' })).toBeNull()
    expect(nextRovingIndex(' ', 0, 3, { axis: 'vertical' })).toBeNull()
    expect(nextRovingIndex('ArrowDown', -1, 3, { axis: 'vertical' })).toBeNull()
  })
})

describe('roving focus in the DOM', () => {
  function mountList() {
    document.body.innerHTML = '<div id="list"><div data-rove tabindex="0"><button></button></div><div data-rove tabindex="0"></div></div>'
    const list = document.querySelector<HTMLElement>('#list')!
    list.addEventListener('focusin', syncRovingTabStop)
    list.addEventListener('keydown', event => moveRovingFocus(event, { axis: 'vertical' }))
    return { list, items: [...list.querySelectorAll<HTMLElement>('[data-rove]')] }
  }
  const press = (target: Element, init: KeyboardEventInit) => {
    const event = new KeyboardEvent('keydown', { bubbles: true, cancelable: true, ...init })
    target.dispatchEvent(event)
    return event
  }

  it('keeps one tab stop that follows the focused row', () => {
    const { items } = mountList()
    items[0].focus()
    expect(items.map(item => item.tabIndex)).toEqual([0, -1])
    const event = press(items[0], { key: 'ArrowDown' })
    expect(event.defaultPrevented).toBe(true)
    expect(document.activeElement).toBe(items[1])
    expect(items.map(item => item.tabIndex)).toEqual([-1, 0])
  })

  it('always keeps one tab stop while rows come and go', () => {
    const { list, items } = mountList()
    const stops = () => [...list.querySelectorAll<HTMLElement>('[data-rove]')].map(item => item.tabIndex)
    items[1].focus()
    items[1].remove()
    expect(stops()).toEqual([-1])
    ensureRovingTabStop(list)
    expect(stops()).toEqual([0])

    // 新来的一行排在前面，已经聚焦的那行不受影响
    items[0].focus()
    items[0].insertAdjacentHTML('beforebegin', '<div data-rove tabindex="0"></div>')
    ensureRovingTabStop(list)
    expect(stops()).toEqual([-1, 0])
    items[0].blur()
    list.firstElementChild!.setAttribute('tabindex', '0')
    ensureRovingTabStop(list)
    expect(stops()).toEqual([0, -1])
    ensureRovingTabStop(null)
  })

  it('ignores modified arrows and keys pressed on controls inside a row', () => {
    const { items } = mountList()
    items[0].focus()
    expect(press(items[0], { key: 'ArrowDown', metaKey: true }).defaultPrevented).toBe(false)
    expect(press(items[0].querySelector('button')!, { key: 'ArrowDown' }).defaultPrevented).toBe(false)
    expect(document.activeElement).toBe(items[0])
  })
})
