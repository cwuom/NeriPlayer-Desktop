// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, defineComponent, h, nextTick, type App, type Component } from 'vue'
import { createI18n } from 'vue-i18n'
import M3Dialog from '@/components/ui/M3Dialog.vue'
import M3Input from '@/components/ui/M3Input.vue'
import ModDialogFrame from '@/components/mods/dialog/ModDialogFrame.vue'
import { useEscapeClose } from '@/composables/useEscapeClose'
import { installGlobalShortcuts, type ShortcutActions } from '@/modules/shortcuts/globalShortcuts'

let app: App | null = null
const done = vi.fn()

async function mount(root: Component) {
  const i18n = createI18n({ legacy: false, locale: 'en', messages: { en: { common: { confirm: 'OK', cancel: 'Cancel' } } } })
  app = createApp(root)
  app.use(i18n).mount(document.body.appendChild(document.createElement('div')))
  await nextTick()
}

/** macOS 的 WebKit 先结束拼字再发 keydown：isComposing 已经是 false，只剩 keyCode 229 */
function press(key: string, init: KeyboardEventInit = {}) {
  const event = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...init })
  document.querySelector('input')!.dispatchEvent(event)
  return event
}

const imeKeys: [string, KeyboardEventInit][] = [
  ['WebKit', { keyCode: 229 }],
  ['Chromium', { isComposing: true }],
]

beforeEach(() => {
  done.mockReset()
  vi.spyOn(Element.prototype, 'getClientRects').mockReturnValue([{}] as unknown as DOMRectList)
})

afterEach(() => {
  app?.unmount()
  app = null
  document.body.innerHTML = ''
})

describe.each(imeKeys)('keys that belong to the input method (%s)', (_, ime) => {
  it('does not submit a field', async () => {
    await mount(() => h(M3Input, { modelValue: 'にほん', onEnter: done }))
    expect(press('Enter', ime).defaultPrevented).toBe(false)
    expect(done).not.toHaveBeenCalled()
    press('Enter', { keyCode: 13 })
    expect(done).toHaveBeenCalledOnce()
  })

  it('does not confirm a dialog', async () => {
    await mount(() => h(M3Dialog, { open: true, onConfirm: done }, { default: () => h('input') }))
    press('Enter', ime)
    expect(done).not.toHaveBeenCalled()
    press('Enter', { keyCode: 13 })
    expect(done).toHaveBeenCalledOnce()
  })

  it('does not confirm a mod dialog', async () => {
    await mount(() => h(ModDialogFrame, { title: 'Pick', onConfirm: done }, { default: () => h('input') }))
    press('Enter', ime)
    expect(done).not.toHaveBeenCalled()
    press('Enter', { keyCode: 13 })
    expect(done).toHaveBeenCalledOnce()
  })

  it('does not close an overlay', async () => {
    await mount(defineComponent({
      setup() {
        useEscapeClose(() => true, done)
        return () => h('input')
      },
    }))
    press('Escape', ime)
    expect(done).not.toHaveBeenCalled()
    press('Escape', { keyCode: 27 })
    expect(done).toHaveBeenCalledOnce()
  })

  it('does not take the focus away from the field', async () => {
    await mount(() => h('input'))
    const remove = installGlobalShortcuts({} as ShortcutActions, () => ({} as never))
    const input = document.querySelector('input')!
    input.focus()
    press('Escape', ime)
    expect(document.activeElement).toBe(input)
    press('Escape', { keyCode: 27 })
    expect(document.activeElement).not.toBe(input)
    remove()
  })
})
