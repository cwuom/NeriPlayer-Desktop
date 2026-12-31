// @vitest-environment happy-dom
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { afterEach, expect, it, vi } from 'vitest'
import { createApp, h, nextTick, reactive, ref, type App } from 'vue'
import SettingsDialogs from '@/components/settings/SettingsDialogs.vue'
import { useSyncSettings } from '@/components/settings/useSyncSettings'

const sync = vi.hoisted(() => ({ disconnectWebDav: vi.fn(async () => {}) }))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key, locale: { value: 'en' } }) }))
vi.mock('@/stores/settings', () => ({ useSettingsStore: () => reactive({ darkMode: '', colorMode: '', themeColor: '' }) }))
vi.mock('@/stores/sync', () => ({ useSyncStore: () => sync }))
vi.mock('@/stores/player', () => ({ usePlayerStore: vi.fn() }))
vi.mock('@/stores/listenTogether', () => ({ useListenTogetherStore: vi.fn() }))
vi.mock('@/components/settings/CookieLoginDialog.vue', () => ({ default: { render: () => null } }))
vi.mock('@/components/settings/ConfigTransferDialogs.vue', () => ({ default: { render: () => null } }))

let app: App | null = null
afterEach(() => { app?.unmount() })

const button = (text: string) => [...document.querySelectorAll('button')].find(item => item.textContent?.trim() === text)!

it('forgets the WebDAV server only after the question was answered', async () => {
  let settings!: ReturnType<typeof useSyncSettings>
  // 其他分区的窗口都关着
  const closed = new Proxy({}, { get: () => ref(false) }) as never
  app = createApp({
    setup() {
      settings = useSyncSettings(async () => {})
      return () => h(SettingsDialogs, { sync: settings, accounts: closed, network: closed, downloads: closed })
    },
  })
  app.mount(document.body.appendChild(document.createElement('div')))

  settings.showClearWebDavConfirm.value = true
  await nextTick()
  button('common.cancel').click()
  await nextTick()
  expect(settings.showClearWebDavConfirm.value).toBe(false)
  expect(sync.disconnectWebDav).not.toHaveBeenCalled()

  settings.showClearWebDavConfirm.value = true
  await nextTick()
  button('settings.clear_config_confirm').click()
  await nextTick()
  expect(sync.disconnectWebDav).toHaveBeenCalledOnce()
  expect(settings.showClearWebDavConfirm.value).toBe(false)
})

it('the button in the WebDAV row asks and has a name', () => {
  const page = readFileSync(join(__dirname, '../../../views/SettingsView.vue'), 'utf8')
  expect(page).not.toContain('disconnectWebDav')
  const row = /<button[^>]*sync-disconnect-btn[^>]*>/.exec(page)?.[0]
  expect(row).toContain('showClearWebDavConfirm = true')
  expect(row).toContain(':aria-label="t(\'settings.clear_config\')"')
})
