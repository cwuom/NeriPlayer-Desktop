// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { installRowKeys } from '@/integrations/rowKeys'
import { installGlobalShortcuts, type ShortcutActions } from '@/modules/shortcuts/globalShortcuts'

const playRow = vi.fn()
const openMenu = vi.fn()
const togglePlay = vi.fn()
let releases: Array<() => void>
let row: HTMLElement
let more: HTMLElement

function press(target: HTMLElement, key: string, init: KeyboardEventInit = {}) {
  target.focus()
  const event = new KeyboardEvent('keydown', { key, code: key === ' ' ? 'Space' : key, bubbles: true, cancelable: true, ...init })
  target.dispatchEvent(event)
  return event
}

beforeEach(() => {
  vi.clearAllMocks()
  document.body.innerHTML = '<div id="row" role="button" tabindex="0" data-press><button id="more"></button><input id="field" /></div>'
  row = document.getElementById('row')!
  more = document.getElementById('more')!
  row.addEventListener('click', playRow)
  more.addEventListener('click', event => { event.stopPropagation(); openMenu() })
  releases = [
    installGlobalShortcuts({ togglePlay, adjustVolume() {}, isOverlayOpen: () => false } as unknown as ShortcutActions, () => ({ local: {}, global: {} })),
    installRowKeys(),
  ]
})
afterEach(() => {
  releases.forEach(release => release())
  document.body.innerHTML = ''
})

describe('row keys', () => {
  it.each(['Enter', ' '])('activates the focused row once with %j, without scrolling or pausing the music', key => {
    expect(press(row, key).defaultPrevented).toBe(true)
    expect(press(row, key, { repeat: true }).defaultPrevented).toBe(true)
    expect(playRow).toHaveBeenCalledOnce()
    // 双击播放模式靠 detail 分辨鼠标和键盘
    expect((playRow.mock.calls[0][0] as MouseEvent).detail).toBe(0)
    expect(togglePlay).not.toHaveBeenCalled()
  })

  it('leaves keys pressed on a control inside the row, other keys and combinations alone', () => {
    press(more, 'Enter')
    press(document.getElementById('field')!, ' ')
    press(row, 'ArrowDown')
    press(row, 'Enter', { ctrlKey: true })
    expect(playRow).not.toHaveBeenCalled()
  })

  it('does not keep focus on a row clicked with the mouse, so Space still pauses', async () => {
    row.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))
    row.focus()
    expect(document.activeElement).not.toBe(row)
    more.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))
    more.focus()
    expect(document.activeElement).toBe(more)
    await new Promise(resolve => setTimeout(resolve))
    row.focus()
    expect(document.activeElement).toBe(row)
  })
})
