import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createHoverPopover, HOVER_CLOSE_DELAY_MS, HOVER_OPEN_DELAY_MS } from '../useHoverPopover'

const mouse = { pointerType: 'mouse', buttons: 0 }
const dragging = { pointerType: 'mouse', buttons: 1 }

function setup(extra: { canOpen?: () => boolean, isEditing?: () => boolean } = {}) {
  const state = { open: false, opens: 0, closes: 0 }
  const popover = createHoverPopover({
    isOpen: () => state.open,
    open: () => { state.open = true; state.opens++ },
    close: () => { state.open = false; state.closes++ },
    ...extra,
  })
  const toggle = () => { state.open = !state.open }
  return { state, popover, toggle }
}

describe('createHoverPopover', () => {
  beforeEach(() => { vi.useFakeTimers() })
  afterEach(() => { vi.useRealTimers() })

  it('opens only after the mouse rests on the button', () => {
    const { state, popover } = setup()
    popover.pointerEnter(mouse)
    vi.advanceTimersByTime(HOVER_OPEN_DELAY_MS - 1)
    expect(state.open).toBe(false)
    vi.advanceTimersByTime(1)
    expect(state.open).toBe(true)
  })

  it('ignores a mouse that only passes over the button', () => {
    const { state, popover } = setup()
    popover.pointerEnter(mouse)
    vi.advanceTimersByTime(HOVER_OPEN_DELAY_MS / 2)
    popover.pointerLeave(mouse)
    vi.advanceTimersByTime(HOVER_OPEN_DELAY_MS * 4)
    expect(state.opens).toBe(0)
  })

  it('stays open while crossing the gap between the button and the popover', () => {
    const { state, popover } = setup()
    popover.pointerEnter(mouse)
    vi.advanceTimersByTime(HOVER_OPEN_DELAY_MS)
    popover.pointerLeave(mouse)
    vi.advanceTimersByTime(HOVER_CLOSE_DELAY_MS - 50)
    popover.pointerEnter(mouse)
    vi.advanceTimersByTime(HOVER_CLOSE_DELAY_MS * 4)
    expect(state.open).toBe(true)
  })

  it('closes a hover-opened popover once the mouse has left', () => {
    const { state, popover } = setup()
    popover.pointerEnter(mouse)
    vi.advanceTimersByTime(HOVER_OPEN_DELAY_MS)
    popover.pointerLeave(mouse)
    vi.advanceTimersByTime(HOVER_CLOSE_DELAY_MS)
    expect(state).toMatchObject({ open: false, closes: 1 })
  })

  it('pins the popover when the button is clicked after a hover', () => {
    const { state, popover, toggle } = setup()
    popover.pointerEnter(mouse)
    vi.advanceTimersByTime(HOVER_OPEN_DELAY_MS)
    popover.click(toggle)
    expect(state.open).toBe(true)
    popover.pointerLeave(mouse)
    vi.advanceTimersByTime(HOVER_CLOSE_DELAY_MS * 4)
    expect(state.open).toBe(true)
    popover.click(toggle)
    expect(state.open).toBe(false)
  })

  it('keeps click-to-toggle for quick clicks and leaves clicked popovers open', () => {
    const { state, popover, toggle } = setup()
    popover.pointerEnter(mouse)
    popover.click(toggle)
    expect(state.open).toBe(true)
    vi.advanceTimersByTime(HOVER_OPEN_DELAY_MS)
    expect(state.opens).toBe(0)
    popover.pointerLeave(mouse)
    vi.advanceTimersByTime(HOVER_CLOSE_DELAY_MS * 4)
    expect(state.open).toBe(true)
  })

  it('does not close while the slider is still being dragged outside', () => {
    const { state, popover } = setup()
    popover.pointerEnter(mouse)
    vi.advanceTimersByTime(HOVER_OPEN_DELAY_MS)
    popover.pointerLeave(dragging)
    vi.advanceTimersByTime(HOVER_CLOSE_DELAY_MS * 4)
    expect(state.open).toBe(true)
    popover.pointerRelease()
    vi.advanceTimersByTime(HOVER_CLOSE_DELAY_MS)
    expect(state.open).toBe(false)
  })

  it('stays open while a value is being typed', () => {
    let editing = true
    const { state, popover } = setup({ isEditing: () => editing })
    popover.pointerEnter(mouse)
    vi.advanceTimersByTime(HOVER_OPEN_DELAY_MS)
    popover.pointerLeave(mouse)
    vi.advanceTimersByTime(HOVER_CLOSE_DELAY_MS)
    expect(state.open).toBe(true)
    editing = false
    popover.pointerEnter(mouse)
    popover.pointerLeave(mouse)
    vi.advanceTimersByTime(HOVER_CLOSE_DELAY_MS)
    expect(state.open).toBe(false)
  })

  it('leaves touch and pen input to click-to-toggle', () => {
    const { state, popover } = setup()
    popover.pointerEnter({ pointerType: 'touch', buttons: 0 })
    popover.pointerEnter({ pointerType: 'pen', buttons: 0 })
    vi.advanceTimersByTime(HOVER_OPEN_DELAY_MS * 4)
    expect(state.opens).toBe(0)
  })

  it('does not take over while another panel is open', () => {
    let otherPanelOpen = true
    const { state, popover } = setup({ canOpen: () => !otherPanelOpen })
    popover.pointerEnter(mouse)
    vi.advanceTimersByTime(HOVER_OPEN_DELAY_MS)
    expect(state.opens).toBe(0)
    otherPanelOpen = false
    popover.pointerLeave(mouse)
    popover.pointerEnter(mouse)
    vi.advanceTimersByTime(HOVER_OPEN_DELAY_MS)
    expect(state.opens).toBe(1)
  })

  it('forgets the hover once something else closed the popover', () => {
    const { state, popover, toggle } = setup()
    popover.pointerEnter(mouse)
    vi.advanceTimersByTime(HOVER_OPEN_DELAY_MS)
    state.open = false
    popover.closed()
    popover.click(toggle)
    expect(state.open).toBe(true)
    popover.pointerLeave(mouse)
    vi.advanceTimersByTime(HOVER_CLOSE_DELAY_MS * 4)
    expect(state.open).toBe(true)
  })
})
