// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import {
  actionForCombo,
  comboFromEvent,
  comboFromMouseEvent,
  comboLabelParts,
  isMouseCombo,
  normalizeShortcutBindings,
  toAccelerator,
  type ShortcutBindings,
} from '@/modules/shortcuts/bindings'
import { installGlobalShortcuts, type ShortcutActions } from '@/modules/shortcuts/globalShortcuts'
import { shortcutRecording } from '@/modules/shortcuts/recording'
import {
  applySystemShortcuts,
  listenGlobalMouseShortcuts,
  pressReachedPageShortcuts,
  systemShortcutFailures,
} from '@/modules/shortcuts/systemShortcuts'

// 平台标志在模块加载时求值，这里换成 getter 才能在用例之间切换
const platform = vi.hoisted(() => ({ mac: false, nativeHook: true }))
vi.mock('@/modules/shortcuts/platform', async importOriginal => ({
  ...(await importOriginal<typeof import('@/modules/shortcuts/platform')>()),
  get isMacPlatform() { return platform.mac },
  get hasNativeMouseHook() { return platform.nativeHook },
}))

const tauri = vi.hoisted(() => ({
  invoked: [] as { command: string; args: unknown }[],
  registered: [] as string[],
  listeners: new Map<string, (event: { payload: string }) => void>(),
  failInvoke: false,
}))
vi.mock('@tauri-apps/api/core', () => ({
  isTauri: () => true,
  invoke: async (command: string, args: unknown) => {
    if (tauri.failInvoke) throw new Error('native side unavailable')
    tauri.invoked.push({ command, args })
    return []
  },
}))
vi.mock('@tauri-apps/api/event', () => ({
  listen: async (name: string, handler: (event: { payload: string }) => void) => {
    tauri.listeners.set(name, handler)
    return () => tauri.listeners.delete(name)
  },
}))
vi.mock('@tauri-apps/plugin-global-shortcut', () => ({
  register: async (accelerator: string) => { tauri.registered.push(accelerator) },
  unregisterAll: async () => {},
}))
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }) }))

const MOUSE_EVENT = 'shortcut:mouse-button'

function mouse(init: MouseEventInit = {}): MouseEvent {
  return new MouseEvent('mousedown', { bubbles: true, cancelable: true, button: 1, ...init })
}

function fakeActions(overlayOpen = false) {
  const triggered: string[] = []
  const actions = new Proxy({} as ShortcutActions, {
    get: (_target, name: string) => {
      // isOverlayOpen 是查询而不是动作，不计入触发记录
      if (name === 'isOverlayOpen') return () => overlayOpen
      return () => { triggered.push(name) }
    },
  })
  return { actions, triggered }
}

let release: (() => void) | null = null

beforeEach(() => {
  platform.mac = false
  platform.nativeHook = true
  tauri.invoked.length = 0
  tauri.registered.length = 0
  tauri.listeners.clear()
  tauri.failInvoke = false
})

afterEach(() => {
  release?.()
  release = null
  shortcutRecording.value = false
  document.body.replaceChildren()
})

describe('mouse shortcut bindings', () => {
  it('maps the middle and side buttons to tokens and ignores left/right clicks', () => {
    expect(comboFromMouseEvent(mouse({ button: 1 }))).toBe('MouseMiddle')
    expect(comboFromMouseEvent(mouse({ button: 3 }))).toBe('MouseBack')
    expect(comboFromMouseEvent(mouse({ button: 4 }))).toBe('MouseForward')
    expect(comboFromMouseEvent(mouse({ button: 0 }))).toBeNull()
    expect(comboFromMouseEvent(mouse({ button: 2 }))).toBeNull()
  })

  it('keeps modifiers in the platform order shared with keyboard combos', () => {
    expect(comboFromMouseEvent(mouse({ button: 3, ctrlKey: true }))).toBe('Mod+MouseBack')
    expect(comboFromMouseEvent(mouse({ button: 3, shiftKey: true, ctrlKey: true }))).toBe('Mod+Shift+MouseBack')
    expect(comboFromMouseEvent(mouse({ button: 4, metaKey: true, altKey: true }))).toBe('Alt+Meta+MouseForward')
    expect(comboFromEvent(new KeyboardEvent('keydown', { key: 'π', code: 'KeyP', ctrlKey: true, altKey: true }))).toBe('Mod+Alt+P')

    platform.mac = true
    expect(comboFromMouseEvent(mouse({ button: 1, metaKey: true }))).toBe('Mod+MouseMiddle')
    expect(comboFromMouseEvent(mouse({ button: 1, ctrlKey: true, shiftKey: true }))).toBe('Ctrl+Shift+MouseMiddle')
    expect(comboFromEvent(new KeyboardEvent('keydown', { key: 'π', code: 'KeyP', metaKey: true, altKey: true }))).toBe('Mod+Alt+P')
  })

  it('normalizes stored mouse tokens and reports them as mouse combos', () => {
    const normalized = normalizeShortcutBindings({
      local: { toggle_play: 'mouseback' },
      global: { toggle_play: 'MouseForward' },
    })
    expect(normalized.local).toEqual({ toggle_play: 'MouseBack' })
    expect(normalized.global).toEqual({ toggle_play: 'MouseForward' })
    expect(isMouseCombo('MouseBack')).toBe(true)
    expect(isMouseCombo('Mod+MouseBack')).toBe(true)
    expect(isMouseCombo('Mod+Space')).toBe(false)
    expect(isMouseCombo('')).toBe(false)
  })

  it('never converts mouse combos to a system shortcut accelerator', () => {
    expect(toAccelerator('MouseBack')).toBeNull()
    expect(toAccelerator('Mod+MouseMiddle')).toBeNull()
    expect(toAccelerator('Mod+Alt+Space')).toBe('CommandOrControl+Alt+Space')
  })

  it('labels mouse keys through the caller translation and falls back to the token', () => {
    expect(comboLabelParts('MouseBack')).toEqual(['MouseBack'])
    expect(comboLabelParts('Mod+MouseForward')).toEqual(['Ctrl', 'MouseForward'])
    const translate = (key: string) => `t:${key}`
    expect(comboLabelParts('MouseMiddle', translate)).toEqual(['t:shortcuts.mouse_middle'])
    expect(comboLabelParts('MouseBack', translate)).toEqual(['t:shortcuts.mouse_back'])
    expect(comboLabelParts('Mod+MouseForward', translate)).toEqual(['Ctrl', 't:shortcuts.mouse_forward'])
  })

  it('finds the action holding a combo', () => {
    expect(actionForCombo({ next: 'MouseForward', like: 'Mod+L' }, 'MouseForward')).toBe('next')
    expect(actionForCombo({ next: 'MouseForward' }, 'MouseBack')).toBeUndefined()
  })
})

describe('in-app mouse shortcuts', () => {
  function install(bindings: ShortcutBindings, options: { globalEnabled?: boolean; overlayOpen?: boolean } = {}) {
    const { actions, triggered } = fakeActions(options.overlayOpen)
    release = installGlobalShortcuts(actions, () => bindings, () => options.globalEnabled ?? false)
    return triggered
  }

  it('runs the bound action, claims the event and leaves left/right clicks alone', () => {
    const triggered = install({ local: { toggle_play: 'MouseBack' }, global: {} })

    const side = mouse({ button: 3 })
    document.body.dispatchEvent(side)
    expect(triggered).toEqual(['togglePlay'])
    expect(side.defaultPrevented).toBe(true)

    const left = mouse({ button: 0 })
    document.body.dispatchEvent(left)
    expect(triggered).toEqual(['togglePlay'])
    expect(left.defaultPrevented).toBe(false)
  })

  it('ignores unbound buttons, middle clicks in inputs, recording and events handled elsewhere', () => {
    const triggered = install({ local: { toggle_play: 'MouseMiddle' }, global: {} })

    const unbound = mouse({ button: 4 })
    document.body.dispatchEvent(unbound)
    expect(unbound.defaultPrevented).toBe(false)

    // 输入框里的中键在 X11 下是粘贴
    const field = document.createElement('input')
    document.body.append(field)
    field.dispatchEvent(mouse({ button: 1 }))

    shortcutRecording.value = true
    document.body.dispatchEvent(mouse({ button: 1 }))
    shortcutRecording.value = false

    const handled = document.createElement('div')
    handled.addEventListener('mousedown', event => event.preventDefault())
    document.body.append(handled)
    handled.dispatchEvent(mouse({ button: 1 }))

    expect(triggered).toEqual([])
  })

  it('handles side buttons over inputs, which have no text behavior to protect', () => {
    const triggered = install(
      { local: { toggle_play: 'MouseBack' }, global: { like: 'MouseForward' } },
      { globalEnabled: true },
    )
    const field = document.createElement('input')
    document.body.append(field)

    const local = mouse({ button: 3 })
    field.dispatchEvent(local)
    expect(triggered).toEqual(['togglePlay'])
    expect(local.defaultPrevented).toBe(true)

    // 原生钩子负责的全局侧键也要认领，历史导航不能跟着跳页
    const native = mouse({ button: 4 })
    field.dispatchEvent(native)
    expect(triggered).toEqual(['togglePlay'])
    expect(native.defaultPrevented).toBe(true)
  })

  it('defers to the native hook when the same combo is bound globally on Windows', () => {
    const triggered = install(
      { local: { toggle_play: 'MouseBack' }, global: { toggle_play: 'MouseBack' } },
      { globalEnabled: true },
    )
    const event = mouse({ button: 3 })
    document.body.dispatchEvent(event)
    expect(triggered).toEqual([])
    // 仍然认领这次按键，历史导航不能再跟着后退
    expect(event.defaultPrevented).toBe(true)
  })

  it('claims a globally bound button even without a matching in-app binding', () => {
    const triggered = install({ local: {}, global: { like: 'MouseForward' } }, { globalEnabled: true })
    const event = mouse({ button: 4 })
    document.body.dispatchEvent(event)
    expect(triggered).toEqual([])
    expect(event.defaultPrevented).toBe(true)
  })

  it('keeps the in-app action when no native hook takes the global binding', () => {
    const bindings = { local: { toggle_play: 'MouseBack' }, global: { toggle_play: 'MouseBack' } }
    const disabled = install(bindings, { globalEnabled: false })
    document.body.dispatchEvent(mouse({ button: 3 }))
    expect(disabled).toEqual(['togglePlay'])
    release?.()

    // macOS / Linux 没有原生鼠标钩子，全局绑定不能让应用内动作失效
    platform.nativeHook = false
    const withoutHook = install(bindings, { globalEnabled: true })
    document.body.dispatchEvent(mouse({ button: 3 }))
    expect(withoutHook).toEqual(['togglePlay'])
  })

  it('only lets play/pause through while an overlay is open', () => {
    const triggered = install(
      { local: { next: 'MouseForward', toggle_play: 'MouseMiddle' }, global: {} },
      { overlayOpen: true },
    )
    const next = mouse({ button: 4 })
    document.body.dispatchEvent(next)
    expect(triggered).toEqual([])
    expect(next.defaultPrevented).toBe(true)

    document.body.dispatchEvent(mouse({ button: 1 }))
    expect(triggered).toEqual(['togglePlay'])
  })

  it('still resolves keyboard shortcuts and removes both listeners on uninstall', () => {
    const triggered = install({ local: { toggle_play: 'MouseBack' }, global: {} })
    document.body.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', code: 'ArrowRight', ctrlKey: true, bubbles: true, cancelable: true }))
    expect(triggered).toEqual(['next'])

    release?.()
    release = null
    document.body.dispatchEvent(mouse({ button: 3 }))
    document.body.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', code: 'ArrowRight', ctrlKey: true, bubbles: true }))
    expect(triggered).toEqual(['next'])
  })
})

describe('shortcut presses replayed after a tray restore', () => {
  it('skips only presses that happened after this page took over the system shortcuts', async () => {
    const before = Date.now() - 1
    expect(pressReachedPageShortcuts(before)).toBe(false)
    await applySystemShortcuts(normalizeShortcutBindings({}), true, fakeActions().actions)
    expect(pressReachedPageShortcuts(before)).toBe(false)
    expect(pressReachedPageShortcuts(Date.now())).toBe(true)
  })
})

describe('global mouse shortcuts', () => {
  const bindings: ShortcutBindings = {
    local: {},
    global: { toggle_play: 'MouseBack', next: 'Mod+MouseForward', like: 'MouseBack' },
  }

  it('sends mouse combos to the native hook instead of the shortcut plugin', async () => {
    const { actions } = fakeActions()
    await applySystemShortcuts(bindings, true, actions)

    expect(tauri.invoked).toEqual([
      { command: 'set_global_mouse_shortcuts', args: { buttons: ['MouseBack', 'Mod+MouseForward'] } },
    ])
    expect(tauri.registered).toContain('CommandOrControl+Alt+ArrowLeft')
    expect(tauri.registered.some(accelerator => accelerator.includes('Mouse'))).toBe(false)
    // 鼠标键不是注册失败
    expect(systemShortcutFailures.value).toEqual([])
  })

  it('clears the native bindings when global shortcuts are off and survives native errors', async () => {
    const { actions } = fakeActions()
    await applySystemShortcuts(bindings, false, actions)
    expect(tauri.invoked).toEqual([{ command: 'set_global_mouse_shortcuts', args: { buttons: [] } }])

    tauri.failInvoke = true
    await expect(applySystemShortcuts(bindings, true, actions)).resolves.toBeUndefined()
  })

  it('dispatches native events only while global shortcuts are on and not recording', async () => {
    const { actions, triggered } = fakeActions()
    let enabled = true
    release = listenGlobalMouseShortcuts(actions, () => bindings, () => enabled)
    await Promise.resolve()
    const emit = (payload: string) => tauri.listeners.get(MOUSE_EVENT)?.({ payload })

    emit('Mod+MouseForward')
    emit('MouseMiddle')
    expect(triggered).toEqual(['next'])

    // 关闭开关、开始录制时原生侧是异步清空的，期间到达的事件不能触发
    enabled = false
    emit('MouseBack')
    enabled = true
    shortcutRecording.value = true
    emit('MouseBack')
    shortcutRecording.value = false
    expect(triggered).toEqual(['next'])

    const handler = tauri.listeners.get(MOUSE_EVENT)
    release()
    release = null
    handler?.({ payload: 'MouseBack' })
    expect(triggered).toEqual(['next'])
    await Promise.resolve()
    expect(tauri.listeners.has(MOUSE_EVENT)).toBe(false)
  })
})
