// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, defineComponent, h, nextTick, ref, type App } from 'vue'
import { createI18n } from 'vue-i18n'
import M3Dialog from '@/components/ui/M3Dialog.vue'

const open = ref(false)
const confirm = vi.fn()
let app: App | null = null

/** 页面上一个打开窗口的按钮，窗口里一个输入框和默认的取消、确认 */
function mount(autofocus = false) {
  const i18n = createI18n({ legacy: false, locale: 'en', messages: { en: { common: { confirm: 'OK', cancel: 'Cancel' } } } })
  const Input = defineComponent({
    mounted() { if (autofocus) (this.$el as HTMLElement).focus() },
    render: () => h('input', { id: 'field' }),
  })
  app = createApp(() => [
    h('button', { id: 'opener' }),
    h(M3Dialog, { open: open.value, title: 'Pick', 'onUpdate:open': (value: boolean) => { open.value = value }, onConfirm: confirm },
      { default: () => h(Input) }),
  ])
  app.use(i18n).mount(document.body.appendChild(document.createElement('div')))
}

const element = (selector: string) => document.querySelector<HTMLElement>(selector)!
const panel = () => element('.m3-dialog')
const focused = () => document.activeElement

async function show() {
  element('#opener').focus()
  open.value = true
  await nextTick()
  await nextTick()
}

function press(key: string, init: KeyboardEventInit = {}) {
  focused()!.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...init }))
}

beforeEach(() => {
  open.value = false
  confirm.mockReset()
  // happy-dom 不排版，默认没有可见区域
  vi.spyOn(Element.prototype, 'getClientRects').mockReturnValue([{}] as unknown as DOMRectList)
})

afterEach(() => {
  app?.unmount()
  app = null
  document.body.innerHTML = ''
})

describe('dialog focus', () => {
  it('moves into the dialog and returns to the control that opened it', async () => {
    mount()
    await show()
    expect(focused()).toBe(panel())
    open.value = false
    await nextTick()
    expect(focused()).toBe(element('#opener'))
  })

  it('cycles through the dialog controls in both directions', async () => {
    mount()
    await show()
    const [cancel, ok] = document.querySelectorAll('.m3-dialog button')
    const order = [element('#field'), cancel, ok]
    for (const expected of [...order, order[0]]) {
      press('Tab')
      expect(focused()).toBe(expected)
    }
    for (const expected of [ok, cancel, order[0]]) {
      press('Tab', { shiftKey: true })
      expect(focused()).toBe(expected)
    }
    panel().focus()
    press('Tab', { shiftKey: true })
    expect(focused()).toBe(ok)
  })

  it('keeps Tab inside after the focused control was removed', async () => {
    mount()
    await show()
    element('#field').focus()
    element('#field').blur()
    press('Tab')
    expect(focused()).toBe(element('#field'))
    open.value = false
    await nextTick()
    element('#opener').blur()
    press('Tab')
    expect(focused()).toBe(document.body)
  })

  it('also reaches the undo of a toast and comes back from it', async () => {
    mount()
    await show()
    const undo = document.body.appendChild(document.createElement('button'))
    undo.className = 'toast-action'
    element('#field').focus()
    press('Tab', { shiftKey: true })
    expect(focused()).toBe(undo)
    press('Tab')
    expect(focused()).toBe(element('#field'))

    undo.focus()
    open.value = false
    await nextTick()
    expect(focused(), 'the toast is gone in a few seconds').toBe(element('#opener'))
  })

  it('returns to the dialog below when the button that opened the upper one is gone', async () => {
    mount()
    await show()
    const action = document.body.appendChild(document.createElement('button'))
    action.focus()
    const upperOpen = ref(true)
    const upper = createApp(() => h(M3Dialog, { open: upperOpen.value, title: 'Update' }))
    upper.use(createI18n({ legacy: false, locale: 'en', messages: { en: { common: { confirm: 'OK', cancel: 'Cancel' } } } }))
    upper.mount(document.body.appendChild(document.createElement('div')))
    await nextTick()
    await nextTick()
    expect(focused()).toBe(document.querySelectorAll('.m3-dialog')[1])
    action.remove()
    upperOpen.value = false
    await nextTick()
    expect(focused()).toBe(panel())
    upper.unmount()
  })

  it('leaves focus alone when the content took it or it already moved elsewhere', async () => {
    mount(true)
    await show()
    expect(focused()).toBe(element('#field'))
    const other = document.body.appendChild(document.createElement('button'))
    other.focus()
    open.value = false
    await nextTick()
    expect(focused()).toBe(other)
  })

  it('confirms with Enter from a field, but not from the key press that opened the dialog', async () => {
    mount()
    await show()
    press('Enter')
    element('#field').focus()
    press('Enter', { repeat: true })
    expect(confirm).not.toHaveBeenCalled()
    press('Enter')
    expect(confirm).toHaveBeenCalledOnce()
  })
})
