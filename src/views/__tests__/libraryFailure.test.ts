// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { createApp, nextTick, reactive, type App } from 'vue'
import { createInvokeRouter, flushPromises } from '@/stores/__tests__/storeTestUtils'
import { MemoryStorage } from '@/modules/__tests__/memoryStorage'
// 整页的代码不少，放在测试里现加载的话，电脑忙时会超过单条测试的时限
import LibraryView from '@/views/LibraryView.vue'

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
  useRoute: () => reactive({ name: 'library', path: '/library', query: {} }),
  useRouter: () => ({ push: vi.fn(), replace: vi.fn() }),
}))
vi.mock('@/components/BilibiliCoverImage.vue', () => ({ default: { render: () => null } }))

let app: App | null = null
let failure: string | null = null
const page = () => document.body.textContent!

beforeEach(async () => {
  vi.stubGlobal('localStorage', new MemoryStorage())
  vi.stubGlobal('IntersectionObserver', class { observe() {} disconnect() {} })
  const router = mocks.router = createInvokeRouter()
  const read = (rows: unknown[]) => () => { if (failure) throw failure; return rows }
  router.on('list_playlists', read([{ id: 7, name: 'Mix', track_count: 1, modified_at: 0, cover_url: null }]))
  router.on('list_favorite_playlists', read([{ id: '9', name: 'Saved', source: 'netease', trackCount: 1 }]))
})

afterEach(() => {
  app?.unmount()
  app = null
  document.body.innerHTML = ''
  vi.unstubAllGlobals()
})

async function open() {
  const pinia = createPinia()
  setActivePinia(pinia)
  app = createApp(LibraryView)
  app.use(pinia).mount(document.body.appendChild(document.createElement('div')))
  await flushPromises()
}

async function press(element: HTMLElement | null | undefined) {
  element!.click()
  await flushPromises()
  await nextTick()
}

describe('a library that cannot be read', () => {
  it.each([
    ['Database error: unable to open database file', 'library.load_failed_reason'],
    ['User database schema v99 was created by a newer NeriPlayer build (supported: v5)', 'library.load_failed_newer'],
  ])('is not shown as an empty one: %s', async (error, reason) => {
    failure = error
    await open()
    expect(page()).toContain(reason)
    expect(page()).not.toContain('library.playlist_empty_title')
    failure = null
    await press(document.querySelector<HTMLElement>('.load-failed-retry'))
    expect(page()).toContain('Mix')
    expect(page()).not.toContain(reason)
  })

  it('says the same for the favorites', async () => {
    failure = 'Database error: disk I/O error'
    await open()
    await press([...document.querySelectorAll<HTMLElement>('.tab-chip')]
      .find(item => item.textContent?.includes('library.tab_favorites')))
    expect(page()).toContain('library.load_failed_reason')
    expect(page()).not.toContain('library.favorite_empty')
  })
})
