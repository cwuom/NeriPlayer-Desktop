// @vitest-environment happy-dom
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, nextTick, type App } from 'vue'
import { createI18n } from 'vue-i18n'
import en from '@/i18n/en.json'
import { MemoryStorage } from '@/modules/__tests__/memoryStorage'
import UpdateDialog from '@/components/UpdateDialog.vue'
import { useUpdateStore } from '@/stores/update'
import { createInvokeRouter, deferred, flushPromises } from '@/stores/__tests__/storeTestUtils'

const mocks = vi.hoisted(() => ({
  router: null as ReturnType<typeof import('@/stores/__tests__/storeTestUtils').createInvokeRouter> | null,
}))
vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => mocks.router!.invoke(command, args),
}))
vi.mock('@tauri-apps/api/event', () => ({ listen: async () => () => {} }))
vi.mock('@/i18n', () => ({ default: { global: { t: (key: string) => key } } }))
vi.mock('@/modules/links/openExternalUrl', () => ({ openExternalUrl: vi.fn() }))
vi.mock('@/modules/persistence/userData', () => ({ preloadedUserData: () => null }))
vi.mock('@/utils/logger', () => ({
  createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }),
}))

const blocked = () => { throw { code: 'network', message: 'connect timeout' } }
const upToDate = {
  status: 'upToDate', currentVersion: '1.0.0', latestVersion: null, releaseUrl: null,
  inApp: false, unsupportedReason: null, summary: null,
}

let app: App | null = null
let pinia: ReturnType<typeof createPinia>

beforeEach(() => {
  vi.stubGlobal('localStorage', new MemoryStorage())
  pinia = createPinia()
  setActivePinia(pinia)
  mocks.router = createInvokeRouter()
  mocks.router.on('update_set_proxies', () => undefined)
  mocks.router.on('probe_platform_connectivity', () => true)
  app = createApp(UpdateDialog)
  app.use(pinia)
  app.use(createI18n({ legacy: false, locale: 'en', messages: { en } }))
  app.mount(document.body.appendChild(document.createElement('div')))
})
afterEach(() => {
  app?.unmount()
  app = null
  document.body.innerHTML = ''
  vi.unstubAllGlobals()
})

const dialog = () => document.querySelector('[role="dialog"]')
const buttons = () => [...document.querySelectorAll<HTMLButtonElement>('.dialog-actions button')]
const labels = () => buttons().map(button => button.textContent?.trim())
const press = (label: string) => buttons().find(button => button.textContent?.trim() === label)!.click()

describe('UpdateDialog', () => {
  it('says who runs the proxies and what they can see before one is used', async () => {
    mocks.router!.on('update_check', blocked, () => upToDate)
    await useUpdateStore().checkForUpdates({ manual: true })
    await nextTick()

    const text = dialog()!.textContent
    expect(dialog()!.getAttribute('aria-label')).toBe('Turn on the GitHub proxy?')
    expect(text).toContain('Couldn’t reach GitHub')
    expect(text).toContain('run by third parties, not by NeriPlayer: gh-proxy.com, gh-proxy.org')
    expect(text).toContain('see your IP address and the files you download')
    expect(labels()).toEqual(['Close', 'Try again', 'Turn on and retry'])
    expect(mocks.router!.callsOf('update_set_proxies').map(call => call.args?.proxies)).toEqual([[]])

    press('Turn on and retry')
    await flushPromises()
    expect(mocks.router!.callsOf('update_set_proxies').at(-1)!.args).toEqual({
      proxies: ['https://gh-proxy.com/', 'https://gh-proxy.org/'],
    })
    expect(dialog()!.textContent).toContain('You’re up to date (1.0.0)')
    expect(labels()).toEqual(['Close'])
  })

  it('tries again without a proxy when asked to, and shows what it is doing meanwhile', async () => {
    const second = deferred<typeof upToDate>()
    mocks.router!.on('update_check', blocked, () => second.promise)
    await useUpdateStore().checkForUpdates({ manual: true })
    await nextTick()
    press('Try again')
    await flushPromises()
    expect(dialog()!.textContent).toContain('Checking for updates…')
    // 还没查完，不能出现“立即更新”这类按钮
    expect(labels()).toEqual(['Close'])
    second.resolve(upToDate)
    await flushPromises()
    expect(mocks.router!.callsOf('update_set_proxies').every(call => (call.args?.proxies as string[]).length === 0)).toBe(true)
  })

  it('does not mention proxies for problems they cannot solve', async () => {
    mocks.router!.on('update_check', () => { throw { code: 'clock', message: 'certificate expired' } })
    const store = useUpdateStore()
    await store.checkForUpdates({ manual: true })
    store.openDialog()
    await nextTick()
    expect(dialog()!.textContent).toContain('date and time')
    expect(dialog()!.textContent).not.toContain('proxy')
    expect(labels()).toEqual(['Close', 'Try again'])
  })
})
