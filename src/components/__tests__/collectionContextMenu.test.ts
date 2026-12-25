// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, defineComponent, h, nextTick, type App, type PropType } from 'vue'
import { createPinia, setActivePinia } from 'pinia'
import { modOf } from '@/modules/mods/__tests__/fixtures'
import { useModsStore } from '@/stores/mods'
import { createInvokeRouter, deferred, flushPromises } from '@/stores/__tests__/storeTestUtils'
import type { ContextMenuActionItem, ContextMenuItem } from '@/utils/contextMenu'
import type { PlaylistFavoriteTarget } from '@/modules/library/playlistFavorite'
import CollectionContextMenu from '../CollectionContextMenu.vue'

const mocks = vi.hoisted(() => ({
  router: null as ReturnType<typeof import('@/stores/__tests__/storeTestUtils').createInvokeRouter> | null,
  toasts: [] as string[],
  menu: { items: [] as ContextMenuItem[], click: null as ((item: ContextMenuActionItem) => void) | null },
}))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => mocks.router!.invoke(command, args),
}))
vi.mock('@/modules/links/openExternalUrl', () => ({ openExternalUrl: vi.fn() }))
vi.mock('vue-router', () => ({ useRouter: () => ({ push: vi.fn() }) }))
vi.mock('@/i18n', () => ({ default: { global: { t: (key: string) => key } } }))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))
vi.mock('@/utils/logger', () => ({
  createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }),
}))
vi.mock('@/stores/toast', () => ({
  useToastStore: () => ({
    show: (text: string, type = 'info') => { mocks.toasts.push(`${type}:${text}`) },
    success: (text: string) => { mocks.toasts.push(`success:${text}`) },
    error: (text: string) => { mocks.toasts.push(`error:${text}`) },
  }),
}))
// 只关心菜单项与点击，不渲染真实的浮层
vi.mock('@/components/ui/ContextMenu.vue', () => ({
  default: defineComponent({
    props: { items: { type: Array as PropType<ContextMenuItem[]>, required: true } },
    emits: ['click'],
    setup(props, { emit }) {
      return () => {
        mocks.menu.items = props.items
        mocks.menu.click = item => emit('click', item)
        return null
      }
    },
  }),
}))

const playlist: PlaylistFavoriteTarget = { source: 'netease', id: '7', name: '城市夜行', trackCount: 8 }
const route = { name: 'netease-playlist', params: { id: '7' } }

let app: App | null = null
let invoke: ReturnType<typeof createInvokeRouter>

function mount() {
  let exposed: InstanceType<typeof CollectionContextMenu> | null = null
  const root = document.createElement('div')
  document.body.append(root)
  app = createApp({ render: () => h(CollectionContextMenu, { ref: (value: unknown) => { exposed = value as typeof exposed } }) })
  app.mount(root)
  return () => exposed!
}

function favoriteItem() {
  return mocks.menu.items.find((item): item is ContextMenuActionItem => !item.separator && item.id === 'favorite')
}

beforeEach(() => {
  setActivePinia(createPinia())
  invoke = createInvokeRouter()
  mocks.router = invoke
  mocks.toasts = []
  mocks.menu = { items: [], click: null }
})

afterEach(() => {
  app?.unmount()
  app = null
  document.body.innerHTML = ''
})

describe('CollectionContextMenu favorites', () => {
  it('offers no favorite item for targets that are not remote playlists', async () => {
    const menu = mount()
    menu().open(new MouseEvent('contextmenu'), { route: { name: 'local-artist', params: { name: 'A' } } })
    await nextTick()
    expect(mocks.menu.items.length).toBe(3)
    expect(favoriteItem()).toBeUndefined()
  })

  it('stays disabled until the saved state is known, then favorites without a track snapshot', async () => {
    const state = deferred<boolean>()
    invoke.on('is_playlist_favorite', () => state.promise)
    invoke.on('set_playlist_favorite', args => args?.favorite)
    const menu = mount()
    menu().open(new MouseEvent('contextmenu'), { route }, playlist)
    await nextTick()
    expect(favoriteItem()).toMatchObject({ label: 'library.favorite_playlist', disabled: true })

    state.resolve(false)
    await flushPromises()
    await nextTick()
    expect(favoriteItem()).toMatchObject({ label: 'library.favorite_playlist', disabled: false })

    mocks.menu.click!(favoriteItem()!)
    await flushPromises()
    const [call] = invoke.callsOf('set_playlist_favorite')
    expect(call.args).toMatchObject({ favorite: true, tracks: [], playlist: { source: 'netease', id: '7' } })
    expect(mocks.toasts).toEqual(['success:library.favorite_added'])
  })

  it('offers removal for a saved playlist and ignores a late answer for the previous target', async () => {
    const stale = deferred<boolean>()
    invoke.on('is_playlist_favorite', () => stale.promise, () => true)
    invoke.on('set_playlist_favorite', args => args?.favorite)
    const menu = mount()
    menu().open(new MouseEvent('contextmenu'), { route }, playlist)
    menu().open(new MouseEvent('contextmenu'), { route }, { ...playlist, id: '8' })
    await flushPromises()
    stale.resolve(false)
    await flushPromises()
    await nextTick()
    expect(favoriteItem()).toMatchObject({ label: 'library.unfavorite_playlist', disabled: false })

    mocks.menu.click!(favoriteItem()!)
    await flushPromises()
    expect(invoke.callsOf('set_playlist_favorite')[0].args).toMatchObject({ favorite: false, playlist: { id: '8' } })
    expect(mocks.toasts).toEqual(['success:library.favorite_removed'])
  })
})

describe('CollectionContextMenu items of mods', () => {
  it('come after the own ones and hand the playlist to the script', async () => {
    const item = { id: 'export', title: '导出', icon: null, sources: ['netease'], targets: ['playlist'] }
    useModsStore().mods = [modOf({ allowed: ['ui.menu'], contributions: { menu: [item] } })]
    invoke.on('is_playlist_favorite', () => false)
    invoke.on('mod_tapped', () => 'null')
    const menu = mount()
    menu().open(new MouseEvent('contextmenu'), { route }, playlist)
    await flushPromises()
    await nextTick()
    const added = mocks.menu.items.at(-1) as ContextMenuActionItem
    expect(added).toMatchObject({ label: '导出', note: 'Test' })

    mocks.menu.click!(added)
    await flushPromises()
    const [call] = invoke.callsOf('mod_tapped')
    expect(call.args).toMatchObject({ modId: 'com.example.test', method: 'menu.export' })
    expect(JSON.parse(call.args!.input as string)).toEqual({
      target: 'playlist', playlist: { platform: 'netease', kind: 'playlist', id: '7', title: '城市夜行', songCount: 8 },
    })
    // 歌单没有别的事发生
    expect(invoke.callsOf('set_playlist_favorite')).toEqual([])
  })

  it('stay away when the menu does not know which playlist it is about', async () => {
    useModsStore().mods = [modOf({ allowed: ['ui.menu'], contributions: { menu: [{ id: 'x', title: 'X', icon: null, sources: [], targets: ['playlist'] }] } })]
    const menu = mount()
    menu().open(new MouseEvent('contextmenu'), { route: { name: 'local-artist', params: { name: 'A' } } })
    await nextTick()
    expect(mocks.menu.items.length).toBe(3)
  })
})
