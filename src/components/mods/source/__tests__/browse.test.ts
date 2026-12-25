// @vitest-environment happy-dom
// 用浏览器预览里的示例音源，把搜索、推荐、媒体库和详情页点一遍
import { clearMocks, mockIPC, mockWindows } from '@tauri-apps/api/mocks'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, h, reactive, type App, type Component, type VNode } from 'vue'
import { createMemoryHistory, createRouter, RouterView, type Router } from 'vue-router'
import i18n from '@/i18n'
import type { InstalledMod } from '@/modules/mods/types'
import { useModsStore } from '@/stores/mods'
import { exploreTabs, libraryTabs } from '@/stores/mods/sources'
import ModCollectionView from '@/views/mods/ModCollectionView.vue'
import ModAddTargets from '../ModAddTargets.vue'
import ModExplorePane from '../ModExplorePane.vue'
import ModLibraryPane from '../ModLibraryPane.vue'
import ModLinkResult from '../ModLinkResult.vue'

vi.hoisted(() => {
  const kept = new Map<string, string>()
  vi.stubGlobal('localStorage', {
    getItem: (key: string) => kept.get(key) ?? null, setItem: (key: string, value: string) => { kept.set(key, value) },
    removeItem: (key: string) => { kept.delete(key) }, clear: () => { kept.clear() },
  })
})
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }) }))

const MUSIC = 'com.example.music'
const text = () => document.body.textContent ?? ''
const all = (selector: string) => [...document.querySelectorAll<HTMLElement>(selector)]
const until = (check: () => unknown) => vi.waitFor(() => { if (!check()) throw new Error(`${String(check)}: ${text().slice(0, 600)}`) }, { timeout: 3_000, interval: 10 })

/** 图标字体的名字也算文字，比较按钮时去掉 */
const labelOf = (button: HTMLElement): string => {
  const copy = button.cloneNode(true) as HTMLElement
  copy.querySelectorAll('.material-symbols-rounded').forEach(icon => icon.remove())
  return button.getAttribute('aria-label') ?? (copy.textContent?.trim() || button.title)
}
function press(label: string, within = 'button'): void {
  const found = all(within).find(button => labelOf(button) === label)
  if (!found) throw new Error(`no ${label} in ${all(within).map(labelOf).join(', ')}`)
  found.click()
}

describe('browsing a source', () => {
  let app: App
  let router: Router
  const warnings: string[] = []
  let calls: Array<{ method: string, input: Record<string, unknown> }> = []
  let refuse: string | null = null

  async function start(shown: () => ReturnType<typeof h>, address = '/') {
    router = createRouter({ history: createMemoryHistory(), routes: [
      { path: '/', name: 'home', component: { render: () => null } },
      { path: '/settings', name: 'settings', component: { render: () => null } },
      { path: '/mod/:modId/:kind(playlist|album|artist|section)/:id', name: 'mod-collection', component: ModCollectionView },
    ] })
    app = createApp({ render: shown })
    const pinia = createPinia()
    setActivePinia(pinia)
    app.use(i18n).use(pinia).use(router)
    app.config.warnHandler = message => { warnings.push(message) }
    await useModsStore().connect('zh-CN')
    await router.push(address)
    const root = document.body.appendChild(document.createElement('div'))
    root.className = 'app-layout'
    app.mount(root)
  }
  /** 和 App.vue 一样，换了地址就是新的一页 */
  const pages = () => h(RouterView, null, { default: ({ Component, route }: { Component: VNode, route: { path: string } }) => Component && h(Component, { key: route.path }) })
  const pane = (component: Component, props: () => Record<string, unknown>) => start(() => h(component, props()))
  const asked = (method: string) => calls.filter(call => call.method === method).map(({ input }) => input)

  beforeEach(async () => {
    vi.resetModules()
    warnings.length = 0
    calls = []
    refuse = null
    for (const name of ['IntersectionObserver', 'ResizeObserver']) vi.stubGlobal(name, class { observe() {} disconnect() {} unobserve() {} })
    i18n.global.locale.value = 'zh-CN'
    const { respondMods } = await import('@/dev/previewMods')
    mockWindows('main')
    mockIPC((cmd, args) => {
      const given = args as Record<string, unknown>
      if (cmd === 'mod_call') {
        const method = String(given.method).replace(/^source\./, '')
        calls.push({ method, input: JSON.parse(String(given.input ?? 'null')) as Record<string, unknown> })
        if (method === refuse) throw new Error('the server is asleep')
      }
      if (cmd === 'list_favorite_playlists') return []
      const answer = respondMods(cmd, given) ?? null
      // 预览里的账号是过期的，这里要一个登录着的
      return cmd === 'mod_connect' || cmd === 'mod_list' ? (answer as InstalledMod[]).map(mod => ({ ...mod, accountExpired: false })) : answer
    }, { shouldMockEvents: true })
  })

  afterEach(() => {
    app.unmount()
    clearMocks()
    document.body.innerHTML = ''
    localStorage.clear()
  })

  const musicTab = () => exploreTabs().find(tab => tab.key === `mod:${MUSIC}`)!

  it('shows the sections, one tag as a whole page and the words people search for', async () => {
    const state = reactive({ query: '' })
    await pane(ModExplorePane, () => ({ tab: musicTab(), query: state.query }))
    await until(() => text().includes('编辑挑的歌单'))
    expect(all('.mod-section')).toHaveLength(4)
    expect(all('.server-grid.row')).toHaveLength(3)
    expect(all('.mod-word').map(labelOf)).toContain('适合发呆')
    press('安静')
    await until(() => all('.mod-section').length === 1)
    expect(all('.server-grid.row')).toHaveLength(0)
    expect(asked('explore').at(-1)).toEqual({ tag: 'calm' })
    press('安静')
    await until(() => all('.mod-section').length === 4)
    expect(warnings).toEqual([])
  })

  it('searches each kind and asks again after a failure', async () => {
    const state = reactive({ query: '雨' })
    const focus = { entryId: null, kind: 'artists' }
    await pane(ModExplorePane, () => ({ tab: musicTab(), query: state.query, focus }))
    await until(() => all('.server-card').length === 6)
    expect(asked('search')).toEqual([{ query: '雨', page: 1, kind: 'artists' }])
    press('歌曲')
    await until(() => all('.track-item').length === 12)
    refuse = 'search'
    state.query = '海边'
    await until(() => text().includes('the server is asleep'))
    expect(all('.track-item')).toHaveLength(0)
    refuse = null
    press('重试')
    await until(() => all('.track-item').length === 12)
    state.query = '没有'
    await until(() => text().includes(i18n.global.t('player.no_results')))
    expect(warnings).toEqual([])
  })

  it('lists the account, creates a playlist and filters by name', async () => {
    const state = reactive({ searchQuery: '' })
    await pane(ModLibraryPane, () => ({ tab: libraryTabs().find(tab => tab.key === `mod:${MUSIC}`)!, searchQuery: state.searchQuery }))
    await until(() => text().includes('通勤路上'))
    expect(all('.mod-group-title').map(title => title.textContent)).toEqual(['收藏的歌单5'])
    press(i18n.global.t('library.create_playlist'))
    await until(() => document.querySelector('.mod-playlist-fields input'))
    const input = document.querySelector<HTMLInputElement>('.mod-playlist-fields input')!
    input.value = '周末'
    input.dispatchEvent(new Event('input'))
    await until(() => !all('.m3-dialog button, [role="dialog"] button').find(button => labelOf(button) === i18n.global.t('common.confirm'))?.hasAttribute('disabled'))
    press(i18n.global.t('common.confirm'))
    await until(() => all('.server-card-name').some(name => name.textContent === '周末'))
    expect(asked('create')).toEqual([{ title: '周末' }])
    state.searchQuery = '深夜'
    await until(() => all('.server-card').length === 1)
    state.searchQuery = ''
    press('歌手')
    await until(() => asked('savedArtists').length === 1 && all('.server-card').length === 4)
    expect(warnings).toEqual([])
  })

  it('opens a playlist, takes songs out and deletes it', async () => {
    await start(pages)
    await router.push({ name: 'mod-collection', params: { modId: MUSIC, kind: 'playlist', id: 'mine-2' } })
    await until(() => all('.track-item').length === 12)
    expect(document.querySelector('.hero-title')?.textContent).toBe('深夜循环')
    expect(all('.track-item.disabled').length).toBeGreaterThan(0)
    expect(all('.mod-badge').map(badge => badge.textContent)).toContain('录音室')
    press(i18n.global.t('common.multi_select'))
    await until(() => document.querySelector('.selection-toolbar'))
    all('.track-item')[0].click()
    await until(() => all('.track-item.selected').length === 1)
    press(i18n.global.t('mods.removal_confirm'), '.selection-toolbar button, .selection-btn')
    await until(() => text().includes(i18n.global.t('mods.playlist_remove_note')))
    press(i18n.global.t('mods.removal_confirm'), '[role="dialog"] button')
    await until(() => asked('remove').length === 1)
    expect(asked('remove')[0]).toMatchObject({ id: 'mine-2', songs: [{ source: MUSIC }] })
    await until(() => asked('playlist').length === 2 && !document.querySelector('.selection-toolbar'))
    press(i18n.global.t('library.delete_playlist'))
    await until(() => text().includes(i18n.global.t('mods.playlist_delete', ['深夜循环'])))
    press(i18n.global.t('common.delete'), '[role="dialog"] button')
    await until(() => router.currentRoute.value.name === 'home')
    expect(asked('delete')).toEqual([{ id: 'mine-2' }])
    expect(warnings).toEqual([])
  })

  it('opens an album and the page of its artist', async () => {
    await start(pages, `/mod/${MUSIC}/album/album-2`)
    await until(() => all('.track-item').length === 10)
    expect(text()).toContain('录在一间朝北的屋子里')
    await router.push(`/mod/${MUSIC}/artist/artist-1`)
    await until(() => text().includes('四个人的乐队') && all('.track-item').length === 12)
    press('专辑')
    await until(() => all('.server-card').length === 12)
    press('现场')
    await until(() => asked('artistItems').some(({ tab }) => tab === 'live') && all('.track-item').length === 12)
    press('专辑')
    await until(() => all('.server-card').length === 12)
    expect(asked('artistItems').filter(({ tab }) => tab === 'albums')).toHaveLength(1)
    await router.push(`/mod/${MUSIC}/section/lists`)
    await until(() => asked('exploreMore').length === 1)
    expect(warnings).toEqual([])
  })

  it('says so when the mod is gone', async () => {
    await start(pages, '/mod/com.example.missing/album/1')
    await until(() => text().includes(i18n.global.t('mods.failure_stopped')))
  })

  it('recognizes a pasted link', async () => {
    const state = reactive({ url: 'https://music.example.com/song/3' })
    await pane(ModLinkResult, () => ({ url: state.url }))
    await until(() => all('.track-item').length === 1)
    state.url = 'https://music.example.com/list/1'
    await until(() => all('.server-card').length === 1 && !all('.track-item').length)
    expect(asked('open')).toHaveLength(2)
    expect(warnings).toEqual([])
  })

  it('puts songs into a playlist of the source', async () => {
    const done = vi.fn()
    const own = { id: 'netease:1', title: '不存在的歌名', artist: '谁也不是', album: '', durationMs: 1_000, coverUrl: '', audioUrl: '', source: 'netease' }
    await pane(ModAddTargets, () => ({ tracks: [own], onDone: done }))
    press(i18n.global.t('mods.playlist_add', ['示例音乐']))
    await until(() => all('.mod-target-item').length === 3)
    all('.mod-target-item')[1].click()
    await until(() => done.mock.calls.length === 1)
    // 没有拿得准的同一首就不加，免得歌单里混进别的歌
    expect(asked('add')).toEqual([])
    expect(warnings).toEqual([])
  })
})
