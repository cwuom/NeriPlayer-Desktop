// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { installZoomGuard } from '@/integrations/zoomGuard'

let release: (() => void) | null = null

afterEach(() => {
  release?.()
  release = null
})

function wheel(init: WheelEventInit): WheelEvent {
  const event = new WheelEvent('wheel', { cancelable: true, bubbles: true, ...init })
  // happy-dom 的 WheelEvent 不读取修饰键初始值，手动补上
  for (const key of ['ctrlKey', 'metaKey'] as const) {
    Object.defineProperty(event, key, { value: Boolean(init[key]) })
  }
  document.body.dispatchEvent(event)
  return event
}

function keydown(keyCode: number, init: KeyboardEventInit = { ctrlKey: true }): KeyboardEvent {
  const event = new KeyboardEvent('keydown', { cancelable: true, bubbles: true, ...init })
  Object.defineProperty(event, 'keyCode', { value: keyCode })
  document.body.dispatchEvent(event)
  return event
}

describe('installZoomGuard', () => {
  it('cancels pinch / ctrl+wheel page zoom', () => {
    release = installZoomGuard()
    expect(wheel({ ctrlKey: true, deltaY: -40 }).defaultPrevented).toBe(true)
    expect(wheel({ metaKey: true, deltaY: 40 }).defaultPrevented).toBe(true)
  })

  it('keeps ordinary scrolling untouched', () => {
    release = installZoomGuard()
    expect(wheel({ deltaY: 120 }).defaultPrevented).toBe(false)
  })

  it('cancels WebKit gesture zoom events', () => {
    release = installZoomGuard()
    const event = new Event('gesturestart', { cancelable: true })
    window.dispatchEvent(event)
    expect(event.defaultPrevented).toBe(true)
  })

  it('lets pages still receive the pinch it cancels', () => {
    release = installZoomGuard()
    const received = vi.fn()
    document.body.addEventListener('wheel', received, { once: true })
    wheel({ ctrlKey: true, deltaY: -4 })
    expect(received).toHaveBeenCalledOnce()
  })

  it('cancels the browser zoom shortcuts only', () => {
    release = installZoomGuard()
    // 主键盘与小键盘的 + - 0
    for (const code of [187, 189, 48, 107, 109, 96]) expect(keydown(code).defaultPrevented).toBe(true)
    expect(keydown(67).defaultPrevented).toBe(false)
    expect(keydown(187, {}).defaultPrevented).toBe(false)
    // AltGr 在 Windows 上表现为 Ctrl+Alt，是在输入字符
    expect(keydown(48, { ctrlKey: true, altKey: true }).defaultPrevented).toBe(false)
  })

  it('stops guarding after release', () => {
    installZoomGuard()()
    expect(keydown(187).defaultPrevented).toBe(false)
    expect(wheel({ ctrlKey: true, deltaY: -40 }).defaultPrevented).toBe(false)
  })
})
