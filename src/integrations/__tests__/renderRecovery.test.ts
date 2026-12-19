// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { installRenderRecovery } from '@/integrations/renderRecovery'

let frames: Map<number, FrameRequestCallback>
let recover: ReturnType<typeof vi.fn<() => Promise<unknown>>>
let warn: ReturnType<typeof vi.fn<(message: string) => void>>
let release: () => void

function renderFrame() {
  const callbacks = [...frames.values()]
  frames.clear()
  callbacks.forEach(callback => callback(0))
}

function press() {
  document.body.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true }))
}

function setHidden(hidden: boolean) {
  vi.spyOn(document, 'hidden', 'get').mockReturnValue(hidden)
  document.dispatchEvent(new Event('visibilitychange'))
}

beforeEach(() => {
  vi.useFakeTimers()
  frames = new Map()
  let id = 0
  vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => {
    frames.set(++id, callback)
    return id
  })
  vi.stubGlobal('cancelAnimationFrame', (handle: number) => frames.delete(handle))
  recover = vi.fn(async () => undefined)
  warn = vi.fn()
  release = installRenderRecovery({ recover, warn })
})

afterEach(() => {
  release()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
  vi.useRealTimers()
})

describe('installRenderRecovery', () => {
  it('asks the window to resume rendering when a click is followed by no frame', () => {
    press()
    vi.advanceTimersByTime(700)
    expect(recover).not.toHaveBeenCalled()
    vi.advanceTimersByTime(100)
    expect(recover).toHaveBeenCalledTimes(1)
    renderFrame()
    vi.advanceTimersByTime(5_000)
    expect(warn).toHaveBeenCalledTimes(1)
  })

  it('leaves a page that keeps rendering alone', () => {
    press()
    renderFrame()
    vi.advanceTimersByTime(5_000)
    expect(recover).not.toHaveBeenCalled()
    expect(warn).not.toHaveBeenCalled()
  })

  it('accepts a frame that only arrives after a long task', () => {
    press()
    vi.advanceTimersByTime(500)
    renderFrame()
    vi.advanceTimersByTime(5_000)
    expect(recover).not.toHaveBeenCalled()
  })

  it('leaves a window alone when it is minimized or closed to the tray right after the click', () => {
    press()
    vi.advanceTimersByTime(100)
    setHidden(true)
    vi.advanceTimersByTime(5_000)
    expect(recover).not.toHaveBeenCalled()
    expect(warn).not.toHaveBeenCalled()
  })

  it('still recovers a page that was already marked hidden before the click', () => {
    setHidden(true)
    press()
    vi.advanceTimersByTime(750)
    expect(recover).toHaveBeenCalledTimes(1)
    // 恢复时的隐藏再显示不打断复查
    setHidden(true)
    setHidden(false)
    vi.advanceTimersByTime(750)
    expect(warn).toHaveBeenCalledTimes(2)
  })

  it('watches one frame at a time and tries again on the next click when recovery did not help', () => {
    press()
    press()
    vi.advanceTimersByTime(750)
    press()
    expect(recover).toHaveBeenCalledTimes(1)
    vi.advanceTimersByTime(750)
    expect(warn).toHaveBeenCalledTimes(2)
    press()
    vi.advanceTimersByTime(750)
    expect(recover).toHaveBeenCalledTimes(2)
  })

  it('stops watching once released', () => {
    press()
    release()
    vi.advanceTimersByTime(5_000)
    press()
    vi.advanceTimersByTime(5_000)
    expect(recover).not.toHaveBeenCalled()
    expect(frames.size).toBe(0)
  })
})
