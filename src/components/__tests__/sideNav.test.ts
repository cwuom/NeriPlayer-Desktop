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
vi.mock('@/components/ui/GlidePill.vue', () => ({ default: { render: () => null } }))

const { default: SideNav } = await import('../SideNav.vue')

const playlist = (id: string, name: string): LocalPlaylistRecord => ({ id, name, track_count: 1, cover_url: null })

describe('side navigation playlists', () => {
  let app: App
  let router: Router

  beforeEach(async () => {
    const page = defineComponent({ render: () => h('div') })
    router = createRouter({
      history: createMemoryHistory(),
      routes: [
        { path: '/', name: 'home', component: page },
        { path: '/local-playlist/:id', name: 'local-playlist', component: page },
        { path: '/:rest(.*)', component: page },
      ],
    })
    await router.push('/')
    app = createApp(SideNav)
    app.use(router).mount(document.body.appendChild(document.createElement('div')))
  })
  afterEach(() => {
    app.unmount()
    document.body.innerHTML = ''
  })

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

  it('keeps one tab stop when the focused playlist leaves the list', async () => {
    await list(playlist('1', 'A'), playlist('2', 'B'))
    rows()[1].focus()
    await list(playlist('1', 'A'))
    const stops = [...document.querySelectorAll<HTMLElement>('.nav-scroll [data-rove]')].filter(item => item.tabIndex === 0)
    expect(stops.map(item => item.getAttribute('href'))).toEqual(['/'])
  })
})
