// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { createApp, nextTick, reactive, type App } from 'vue'
import { createInvokeRouter, flushPromises } from '@/stores/__tests__/storeTestUtils'
import { MemoryStorage } from '@/modules/__tests__/memoryStorage'
import { useAuthStore } from '@/stores/auth'
// 放在测试里现加载的话，电脑忙时会超过单条测试的时限
import ExploreView from '@/views/ExploreView.vue'

const mocks = vi.hoisted(() => ({
  router: null as ReturnType<typeof import('@/stores/__tests__/storeTestUtils').createInvokeRouter> | null,
}))
vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => mocks.router!.invoke(command, args),
  convertFileSrc: (path: string) => path,
  isTauri: () => false,
}))
vi.mock('@tauri-apps/api/event', () => ({ listen: async () => () => {}, emit: async () => {} }))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key, locale: { value: 'en' } }) }))
vi.mock('@/i18n', () => ({ default: { global: { t: (key: string) => key, locale: { value: 'en' } } } }))
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }) }))
vi.mock('vue-router', () => ({
  useRoute: () => reactive({ name: 'explore', query: {} }),
  useRouter: () => ({ push: vi.fn() }),
}))
vi.mock('@/components/BilibiliCoverImage.vue', () => ({ default: { render: () => null } }))

let app: App | null = null
let online = false
const page = () => document.querySelector<HTMLElement>('.explore-view')!
const retry = () => [...page().querySelectorAll('button')].find(button => button.textContent === 'player.retry')
const offline = () => { throw 'Network error: error sending request' }

async function open() {
  const pinia = createPinia()
  setActivePinia(pinia)
  useAuthStore().statusChecked = true
  app = createApp(ExploreView)
  app.use(pinia).mount(document.body.appendChild(document.createElement('div')))
  await flushPromises()
}

async function choose(platform: string) {
  [...page().querySelectorAll<HTMLElement>('.platform-tab')]
    .find(tab => tab.textContent?.includes(`settings.${platform}_account`))!.click()
  await nextTick()
  await flushPromises()
}

beforeEach(() => {
  online = false
  vi.stubGlobal('localStorage', new MemoryStorage())
  vi.stubGlobal('IntersectionObserver', class { observe() {} disconnect() {} })
  const router = mocks.router = createInvokeRouter()
  router.on('get_high_quality_playlists', () => (online ? { playlists: [{ id: 1, name: 'Morning' }] } : offline()))
  router.on('search', args => (online
    ? [{ id: String(args?.platform), title: 'Live', artist: '', album: '', duration_ms: 0, source: '', cover_url: null }]
    : offline()))
})

afterEach(() => {
  app?.unmount()
  app = null
  document.body.innerHTML = ''
  vi.unstubAllGlobals()
})

describe('Explore without a connection', () => {
  it.each([['netease', 'Morning'], ['bilibili', 'Live'], ['youtube', 'Live']])('%s says why it is empty and loads after Retry', async (platform, title) => {
    await open()
    if (platform !== 'netease') await choose(platform)
    expect(page().textContent).toContain('home.recommend_network_error')

    online = true
    retry()!.click()
    await flushPromises()
    expect(page().textContent).toContain(title)
    expect(page().textContent).not.toContain('home.recommend_network_error')
    expect(retry()).toBeUndefined()
  })
})
