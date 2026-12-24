// @vitest-environment happy-dom

import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { nextTick, reactive } from 'vue'

type Size = { width: number; height: number }

/** 主窗口的替身。`minimized` 与真实的 Windows 一样：无边框窗口最小化后内框是 144×20，不是 0 */
const host = vi.hoisted(() => ({
  windows: true,
  minimized: false,
  inner: { width: 1296, height: 800 },
  position: { x: 300, y: 100 },
  work: { width: 1920, height: 1040 },
  zooms: [] as number[],
  minimums: [] as Array<{ width: number; height: number }>,
  resized: [] as Array<{ width: number; height: number }>,
  moved: undefined as (() => void) | undefined,
  beforeInner: undefined as (() => Promise<void> | void) | undefined,
  beforeOuter: undefined as (() => Promise<void> | void) | undefined,
  afterMinimizedCheck: undefined as (() => void) | undefined,
  watchable: true,
}))

vi.mock('@/modules/shortcuts/platform', () => ({
  isMacPlatform: false,
  get isWindowsPlatform() { return host.windows },
}))
vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => true, invoke: async () => true }))
vi.mock('@tauri-apps/api/webview', () => ({
  getCurrentWebview: () => ({ setZoom: async (value: number) => { host.zooms.push(value) } }),
}))
vi.mock('@tauri-apps/api/window', () => ({
  LogicalSize: class { constructor(public width: number, public height: number) {} },
  PhysicalPosition: class { constructor(public x: number, public y: number) {} },
  currentMonitor: async () => ({ workArea: { size: host.work, position: { x: 0, y: 0 } } }),
  getCurrentWindow: () => ({
    innerSize: async () => {
      await host.beforeInner?.()
      return host.minimized ? { width: 144, height: 20 } : host.inner
    },
    outerSize: async () => {
      await host.beforeOuter?.()
      return host.minimized ? { width: 160, height: 28 } : { width: host.inner.width + 16, height: host.inner.height + 8 }
    },
    outerPosition: async () => host.position,
    scaleFactor: async () => 1,
    isMaximized: async () => false,
    isFullscreen: async () => false,
    isMinimized: async () => {
      const minimized = host.minimized
      host.afterMinimizedCheck?.()
      return minimized
    },
    setMinSize: async (size: Size) => { host.minimums.push({ ...size }) },
    setSize: async (size: Size) => { host.resized.push({ ...size }) },
    setPosition: async () => {},
    onMoved: async (handler: () => void) => {
      if (!host.watchable) throw new Error('listen failed')
      host.moved = handler
      return () => { host.moved = undefined }
    },
    onScaleChanged: async () => () => {},
  }),
}))

let stop: (() => void) | undefined

async function start(uiScale: number) {
  const { installUiScale, uiScaleError, uiScaleMax } = await import('../uiScale')
  const settings = reactive({ uiScale })
  stop = await installUiScale(settings)
  expect(uiScaleError.value).toBe(!host.watchable)
  return { settings, uiScaleMax }
}

/** 窗口移动后等防抖和随后的 IPC 都结束；还原窗口时系统也会发这个事件 */
async function windowMoved() {
  host.moved?.()
  await vi.advanceTimersByTimeAsync(200)
}

beforeEach(() => {
  vi.resetModules()
  vi.useFakeTimers()
  Object.assign(host, {
    windows: true, minimized: false, inner: { width: 1296, height: 800 }, work: { width: 1920, height: 1040 },
    zooms: [], minimums: [], resized: [], moved: undefined, beforeInner: undefined, beforeOuter: undefined,
    afterMinimizedCheck: undefined, watchable: true,
  })
})
afterEach(() => {
  stop?.()
  stop = undefined
  vi.useRealTimers()
})

it.each([
  ['restored', true, 'beforeOuter'],
  ['minimized', false, 'beforeInner'],
] as const)('keeps the scale when the window is %s while its sizes are read', async (_, minimizedAtFirst, between) => {
  const { settings, uiScaleMax } = await start(150)
  expect(host.zooms).toEqual([1.5])
  expect(uiScaleMax.value).toBe(190)
  const minimums = host.minimums.length

  // 内框读到最小化后的 20，外框读到正常的 808：边框被算成 788，1040 高的屏幕只剩 252 可用
  host.minimized = minimizedAtFirst
  host[between] = async () => {
    await new Promise(resolve => setTimeout(resolve, 1))
    host.minimized = !minimizedAtFirst
  }
  await windowMoved()
  expect(host.zooms).toEqual([1.5])
  expect(uiScaleMax.value).toBe(190)
  expect(host.minimums).toHaveLength(minimums)
  expect(settings.uiScale).toBe(150)

  host.beforeInner = host.beforeOuter = undefined
  host.minimized = false
  await windowMoved()
  expect(host.zooms).toEqual([1.5])
  expect(host.resized).toEqual([])
})

it('applies the saved scale when a window minimized at startup is restored right away', async () => {
  host.minimized = true
  host.afterMinimizedCheck = () => {
    host.afterMinimizedCheck = undefined
    host.minimized = false
    host.moved?.()
  }
  await start(150)
  await vi.advanceTimersByTimeAsync(200)
  expect(host.zooms).toEqual([1.5])
  expect(host.minimums).toEqual([{ width: 1080, height: 810 }])
})

it('applies the saved scale but reports the failure when window changes cannot be watched', async () => {
  host.watchable = false
  await start(150)
  expect(host.zooms).toEqual([1.5])
})

it('applies a scale chosen while minimized once the window is restored', async () => {
  const { settings } = await start(100)
  host.minimized = true
  settings.uiScale = 125
  await nextTick()
  await vi.advanceTimersByTimeAsync(200)
  expect(host.zooms).toEqual([1])
  expect(host.resized).toEqual([])

  host.minimized = false
  await windowMoved()
  expect(host.zooms).toEqual([1, 1.25])
  expect(settings.uiScale).toBe(125)
})

it('ignores a window that reports no size', async () => {
  await start(150)
  const minimums = host.minimums.length
  host.inner = { width: 0, height: 0 }
  await windowMoved()
  expect(host.zooms).toEqual([1.5])
  expect(host.minimums).toHaveLength(minimums)
})

it('keeps the scale while the display cannot be read, but still follows the user', async () => {
  const { settings } = await start(150)
  const minimums = host.minimums.length
  host.work = { width: 0, height: 0 }
  await windowMoved()
  expect(host.zooms).toEqual([1.5])
  expect(host.minimums).toHaveLength(minimums)

  settings.uiScale = 125
  await nextTick()
  await vi.advanceTimersByTimeAsync(0)
  expect(host.zooms).toEqual([1.5, 1.25])
})

it('does not wait for a restore event on systems that keep the real size while minimized', async () => {
  host.windows = false
  const { settings } = await start(100)
  host.beforeInner = () => { host.minimized = false }
  host.minimized = true
  settings.uiScale = 125
  await nextTick()
  await vi.advanceTimersByTimeAsync(0)
  expect(host.zooms).toEqual([1, 1.25])
})
