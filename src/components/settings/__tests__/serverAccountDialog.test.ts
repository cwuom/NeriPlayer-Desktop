// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { createApp, h, ref, type App } from 'vue'
import { deferred, flushPromises } from '@/stores/__tests__/storeTestUtils'
import type { ServerProfile } from '@/modules/server/types'
import ServerAccountDialog from '../accounts/ServerAccountDialog.vue'

const mocks = vi.hoisted(() => ({ update: null as (() => Promise<unknown>) | null }))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))
vi.mock('@/stores/toast', () => ({ useToastStore: () => ({ success() {}, error() {} }) }))
vi.mock('@/stores/server', () => ({ useServerStore: () => ({ update: () => mocks.update!(), add: () => mocks.update!() }) }))

const profile = { id: '11111111-1111-4111-8111-111111111111', label: 'Home', baseUrl: 'https://nas.test/', username: 'joe', revision: 1 } as ServerProfile
const open = ref(false)
let app: App | null = null

describe('ServerAccountDialog', () => {
  beforeEach(async () => {
    setActivePinia(createPinia())
    app = createApp(() => h(ServerAccountDialog, { open: open.value, profile, 'onUpdate:open': (value: boolean) => { open.value = value } }))
    app.mount(document.body.appendChild(document.createElement('div')))
    open.value = true
    await flushPromises()
  })

  afterEach(() => {
    app?.unmount()
    open.value = false
    document.body.innerHTML = ''
  })

  // 登录通过后端就会保存；这时让窗口关掉，用户会以为没有改成
  it('stays open until the submitted change has finished', async () => {
    const pending = deferred<unknown>()
    mocks.update = () => pending.promise
    const [cancel, confirm] = document.querySelectorAll<HTMLButtonElement>('.dialog-actions button')
    confirm.click()
    await flushPromises()

    cancel.click()
    document.querySelector<HTMLElement>('.m3-dialog-overlay')!.click()
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
    await flushPromises()
    expect(open.value).toBe(true)
    expect(cancel.getAttribute('aria-disabled')).toBe('true')

    pending.reject(new Error('API error: subsonic:auth'))
    await flushPromises()
    cancel.click()
    await flushPromises()
    expect(open.value).toBe(false)
  })
})
