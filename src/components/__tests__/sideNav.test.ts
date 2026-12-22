// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, defineComponent, h, nextTick, type App } from 'vue'
import { createMemoryHistory, createRouter, type Router } from 'vue-router'
import type { LocalPlaylistRecord } from '@/stores/localPlaylists'

const local = vi.hoisted(() => ({ store: null as unknown as { playlists: LocalPlaylistRecord[] } }))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))
vi.mock('@/stores/settings', () => ({ useSettingsStore: () => ({ devModeEnabled: false }) }))
vi.mock('@/stores/localPlaylists', async () => {
  const { reactive } = await import('vue')
  local.store = reactive({ playlists: [], failed: false, loading: false, start: async () => {} })
  return { useLocalPlaylistsStore: () => local.store }
})
vi.mock('@/components/BilibiliCoverImage.vue', () => ({ default: { render: () => null } }))
vi.mock('@/components/CollectionContextMenu.vue', () => ({ default: { render: () => null } }))
vi.mock('@/components/ui/GlidePill.vue', () => ({
  default: { props: { follow: String }, setup: (props: { follow?: string }) => () => h('i', { 'data-follow': props.follow }) },
}))

const { default: SideNav } = await import('../SideNav.vue')

const playlist = (id: string, name: string): LocalPlaylistRecord => ({ id, name, track_count: 1, cover_url: null })

describe('side navigation playlists', () => {
  let app: App
  let router: Router

  beforeEach(async () => {
    const saved = new Map<string, string>()
    vi.stubGlobal('localStorage', { getItem: (key: string) => saved.get(key) ?? null, setItem: (key: string, value: string) => saved.set(key, value) })
    const page = defineComponent({ render: () => h('div') })
    router = createRouter({
      history: createMemoryHistory(),
      routes: [
        { path: '/', name: 'home', component: page },
        { path: '/local-playlist/:id', name: 'local-playlist', component: page, meta: { section: 'library' } },
        { path: '/:rest(.*)', component: page },
      ],
    })
    await router.push('/')
    mount()
  })
  afterEach(() => {
    app.unmount()
    document.body.innerHTML = ''
    vi.unstubAllGlobals()
  })

  function mount() {
    app = createApp(SideNav)
    app.use(router).mount(document.body.appendChild(document.createElement('div')))
  }
  const title = () => document.querySelector<HTMLButtonElement>('.nav-section-title')!
  const rows = () => [...document.querySelectorAll<HTMLAnchorElement>('.sidebar-playlist')]
  const current = () => rows().filter(row => row.getAttribute('aria-current')).map(row => row.title)
  async function list(...playlists: LocalPlaylistRecord[]) {
    local.store.playlists = playlists
    await nextTick()
  }
  async function open(index: number) {
    rows()[index].click()
    await vi.waitFor(() => expect(current()).toEqual([rows()[index].title]))
  }

  it('lists local playlists and marks the open one', async () => {
    await list(playlist('-1001', '我喜欢的音乐'), playlist('5', 'Road trip'))
    expect(rows().map(row => row.title)).toEqual(['library.liked_songs', 'Road trip'])
    await open(1)
    expect(router.currentRoute.value.path).toBe('/local-playlist/5')
  })

  it('moves the highlight once the start page is resolved, although its path is the same', async () => {
    app.unmount()
    const target = () => document.querySelector('.nav-scroll [data-follow]')!.getAttribute('data-follow')
    const routes = router.getRoutes()
    router = createRouter({ history: createMemoryHistory(), routes })
    mount()
    const before = target()
    await router.isReady()
    await nextTick()
    expect(document.querySelector('a[href="/"]')!.getAttribute('aria-current')).toBe('page')
    expect(target()).not.toBe(before)
  })

  it('keeps one tab stop when the focused playlist leaves the list', async () => {
    await list(playlist('1', 'A'), playlist('2', 'B'))
    rows()[1].focus()
    await list(playlist('1', 'A'))
    const stops = [...document.querySelectorAll<HTMLElement>('.nav-scroll [data-rove]')].filter(item => item.tabIndex === 0)
    expect(stops.map(item => item.getAttribute('href'))).toEqual(['/'])
  })

  it('folds the playlists and stays folded after a restart', async () => {
    await list(playlist('1', 'A'), playlist('2', 'B'))
    title().click()
    await vi.waitFor(() => expect(rows()).toHaveLength(0))
    expect(title().getAttribute('aria-expanded')).toBe('false')

    app.unmount()
    mount()
    await nextTick()
    expect(rows()).toHaveLength(0)

    title().click()
    await nextTick()
    expect(rows().map(row => row.title)).toEqual(['A', 'B'])
  })

  it('points at the library while the open playlist is folded away', async () => {
    await list(playlist('1', 'A'))
    await open(0)
    const library = () => document.querySelector('a[href="/library"]')!.getAttribute('aria-current')
    expect(library()).toBeNull()
    title().click()
    await nextTick()
    expect(library()).toBe('page')
  })
})
