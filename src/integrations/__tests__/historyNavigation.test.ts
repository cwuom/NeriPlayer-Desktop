// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { historyDirectionFromKey, installHistoryNavigation } from '@/integrations/historyNavigation'

let release: (() => void) | null = null
afterEach(() => { release?.(); release = null; document.body.innerHTML = '' })

function key(init: KeyboardEventInit): KeyboardEvent {
  return new KeyboardEvent('keydown', { bubbles: true, cancelable: true, ...init })
}

describe('historyDirectionFromKey', () => {
  it('maps Alt+arrows on every platform', () => {
    expect(historyDirectionFromKey(key({ key: 'ArrowLeft', altKey: true }), false)).toBe(-1)
    expect(historyDirectionFromKey(key({ key: 'ArrowRight', altKey: true }), false)).toBe(1)
  })

  it('maps Cmd+[ and Cmd+] only on macOS', () => {
    expect(historyDirectionFromKey(key({ key: '[', metaKey: true }), true)).toBe(-1)
    expect(historyDirectionFromKey(key({ key: ']', metaKey: true }), true)).toBe(1)
    expect(historyDirectionFromKey(key({ key: '[', metaKey: true }), false)).toBe(0)
  })

  it('ignores other modifier combinations and repeats', () => {
    expect(historyDirectionFromKey(key({ key: 'ArrowLeft', altKey: true, shiftKey: true }), false)).toBe(0)
    expect(historyDirectionFromKey(key({ key: 'ArrowLeft' }), false)).toBe(0)
    expect(historyDirectionFromKey(key({ key: 'ArrowLeft', altKey: true, repeat: true }), false)).toBe(0)
  })
})

function click(button: number, target: EventTarget = window) {
  const init = { button, bubbles: true, cancelable: true }
  target.dispatchEvent(new MouseEvent('mousedown', init))
  target.dispatchEvent(new MouseEvent('mouseup', init))
}

describe('installHistoryNavigation', () => {
  it('navigates with mouse side buttons', () => {
    const actions = { back: vi.fn(), forward: vi.fn() }
    release = installHistoryNavigation(actions)
    click(3)
    click(4)
    click(0)
    expect(actions.back).toHaveBeenCalledTimes(1)
    expect(actions.forward).toHaveBeenCalledTimes(1)
  })

  it('yields side buttons claimed on press by a shortcut or the key recorder', () => {
    const actions = { back: vi.fn(), forward: vi.fn() }
    // 快捷键先于历史导航注册，绑了侧键时在按下时 preventDefault
    const claim = (event: MouseEvent) => event.preventDefault()
    window.addEventListener('mousedown', claim)
    release = installHistoryNavigation(actions)
    click(3)
    window.removeEventListener('mousedown', claim)

    // 设置页录制键位时在捕获阶段截停按下事件，导航根本收不到
    const record = (event: MouseEvent) => { event.preventDefault(); event.stopImmediatePropagation() }
    document.addEventListener('mousedown', record, true)
    click(4, document.body)
    document.removeEventListener('mousedown', record, true)

    expect(actions.back).not.toHaveBeenCalled()
    expect(actions.forward).not.toHaveBeenCalled()

    // 认领结束后侧键恢复导航
    click(3, document.body)
    expect(actions.back).toHaveBeenCalledTimes(1)
  })

  it('leaves Alt+arrow alone while typing', () => {
    const actions = { back: vi.fn(), forward: vi.fn() }
    release = installHistoryNavigation(actions)
    document.body.innerHTML = '<input id="field" />'
    document.getElementById('field')!.dispatchEvent(key({ key: 'ArrowLeft', altKey: true }))
    expect(actions.back).not.toHaveBeenCalled()
    document.body.dispatchEvent(key({ key: 'ArrowLeft', altKey: true }))
    expect(actions.back).toHaveBeenCalledTimes(1)
  })
})
