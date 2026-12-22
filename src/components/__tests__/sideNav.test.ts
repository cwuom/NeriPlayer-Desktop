// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, defineComponent, h, nextTick, type App } from 'vue'
import { createMemoryHistory, createRouter, type Router } from 'vue-router'
import type { ContinuePlaylist } from '@/modules/library/homeContinue'

const recent = vi.hoisted(() => ({ store: null as unknown as { playlists: ContinuePlaylist[] } }))
const departures = vi.hoisted(() => [] as string[])
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))
vi.mock('@/stores/settings', () => ({ useSettingsStore: () => ({ devModeEnabled: false }) }))
vi.mock('@/stores/auth', () => ({ useAuthStore: () => ({ netease: { loggedIn: false } }) }))
vi.mock('@/stores/recommend', () => ({ useRecommendStore: () => ({ userPlaylists: {} }) }))
vi.mock('@/stores/continuePlaylists', async () => {
  const { reactive } = await import('vue')
  recent.store = reactive({ playlists: [], failed: false, loading: false, start: async () => {} })
  return { useContinuePlaylistsStore: () => recent.store }
})
vi.mock('@/modules/layout/pageCoverFlight', () => ({ departCover: (_cover: unknown, _from: string, to: string) => departures.push(to) }))
vi.mock('@/components/BilibiliCoverImage.vue', () => ({ default: { render: () => null } }))
vi.mock('@/components/CollectionContextMenu.vue', () => ({ default: { render: () => null } }))
vi.mock('@/components/ui/GlidePill.vue', () => ({ default: { render: () => null } }))

const { default: SideNav } = await import('../SideNav.vue')

const bili = (name: string, extra: Partial<ContinuePlaylist> = {}) =>
  ({ key: name, id: '5', source: 'bili', subtype: '', name, coverUrl: '', trackCount: 1, ...extra }) as ContinuePlaylist

describe('side navigation playlists', () => {
  let app: App
  let router: Router

  beforeEach(async () => {
    const page = defineComponent({ render: () => h('div') })
    router = createRouter({
      history: createMemoryHistory(),
      routes: [
        { path: '/', name: 'home', component: page },
        { path: '/bili-playlist/:mediaId', name: 'bili-playlist', component: page },
        { path: '/:rest(.*)', component: page },
      ],
    })
    await router.push('/')
    app = createApp(SideNav)
    app.use(router).mount(document.body.appendChild(document.createElement('div')))
    departures.length = 0
  })
  afterEach(() => {
    app.unmount()
    document.body.innerHTML = ''
  })

  const rows = () => [...document.querySelectorAll<HTMLAnchorElement>('.sidebar-playlist')]
  const current = () => rows().filter(row => row.getAttribute('aria-current')).map(row => row.title)
  async function list(...playlists: ContinuePlaylist[]) {
    recent.store.playlists = playlists
    await nextTick()
  }
  async function open(index: number) {
    rows()[index].click()
    await vi.waitFor(() => expect(current()).toEqual([rows()[index].title]))
  }

  it('tells a Bilibili collection from a favourites folder with the same number', async () => {
    await list(bili('Folder'), bili('Collection', { subtype: 'COLLECTION', mid: '7' }))
    await open(0)
    expect(departures).toEqual(['/bili-playlist/5'])
    // 路径没变，页面原地换内容，封面不起飞
    await open(1)
    expect(router.currentRoute.value.query).toMatchObject({ kind: 'collection', mid: '7' })
    expect(departures).toHaveLength(1)
  })

  it('keeps one tab stop when the focused playlist leaves the list', async () => {
    await list(bili('A', { id: '1' }), bili('B', { id: '2' }))
    rows()[1].focus()
    await list(bili('A', { id: '1' }))
    const stops = [...document.querySelectorAll<HTMLElement>('.nav-scroll [data-rove]')].filter(item => item.tabIndex === 0)
    expect(stops.map(item => item.getAttribute('href'))).toEqual(['/'])
  })
})
