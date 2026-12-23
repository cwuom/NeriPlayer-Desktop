// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createApp, nextTick, reactive, ref, type App } from 'vue'
import { createI18n } from 'vue-i18n'

const settings = reactive({
  neteasePlayHistorySyncEnabled: ref(true), biliPlayHistorySyncEnabled: ref(false), serverPlayHistorySyncEnabled: ref(false),
})
const auth = reactive({ netease: { loggedIn: false }, bilibili: { loggedIn: true } })

const servers = reactive({ hasServers: false })

vi.mock('@/stores/server', () => ({ useServerStore: () => servers }))
vi.mock('@/stores/settings', () => ({ useSettingsStore: () => settings }))
vi.mock('@/stores/auth', () => ({ useAuthStore: () => auth }))

let app: App | null = null
afterEach(() => {
  app?.unmount()
  app = null
  document.body.innerHTML = ''
})

async function mount() {
  const { default: PlayHistorySyncSettings } = await import('../accounts/PlayHistorySyncSettings.vue')
  const root = document.createElement('div')
  document.body.append(root)
  app = createApp(PlayHistorySyncSettings)
  app.use(createI18n({ legacy: false, locale: 'en', missingWarn: false, fallbackWarn: false, messages: { en: {} } }))
  app.mount(root)
  await nextTick()
  const [netease, bili, server] = [...root.querySelectorAll<HTMLInputElement>('input[type="checkbox"]')]
  return { netease: netease!, bili: bili!, server: server! }
}

describe('PlayHistorySyncSettings', () => {
  it('lets a signed-out platform turn sync off but not back on', async () => {
    const view = await mount()
    expect(view.netease.checked).toBe(true)
    expect(view.netease.disabled).toBe(false)

    view.netease.click()
    await nextTick()
    expect(settings.neteasePlayHistorySyncEnabled).toBe(false)
    expect(view.netease.disabled).toBe(true)

    // 已登录的平台照常可以开关
    expect(view.bili.disabled).toBe(false)
    view.bili.click()
    await nextTick()
    expect(settings.biliPlayHistorySyncEnabled).toBe(true)
  })

  it('offers server sync only once a music server exists', async () => {
    const view = await mount()
    expect(view.server.disabled).toBe(true)

    servers.hasServers = true
    await nextTick()
    view.server.click()
    await nextTick()
    expect(settings.serverPlayHistorySyncEnabled).toBe(true)

    // 服务器移除后仍可以关掉，免得重新添加时自动恢复上报
    servers.hasServers = false
    await nextTick()
    expect(view.server.disabled).toBe(false)
  })
})
