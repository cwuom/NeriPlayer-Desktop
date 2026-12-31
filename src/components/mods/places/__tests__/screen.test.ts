// @vitest-environment happy-dom
// 用浏览器预览里的假模组，把页面、弹窗和各处的入口从头点到尾
import { clearMocks, mockIPC, mockWindows } from '@tauri-apps/api/mocks'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, h, nextTick, type App, type Component } from 'vue'
import { createWebHashHistory, createRouter, RouterView, type Router } from 'vue-router'
import i18n from '@/i18n'
import { answerMod, refuseMod } from '@/modules/mods/api'
import { toModFailure } from '@/modules/mods/failure'
import { runModOperation } from '@/modules/mods/host'
import { pageTarget } from '@/modules/mods/page/reader'
import { useModsStore } from '@/stores/mods'
import { useModPlacesStore } from '@/stores/mods/places'
import { installModScreen } from '@/stores/mods/screen'
import { openModTarget } from '@/stores/mods/screen/navigation'
import { useToastStore } from '@/stores/toast'
import ModPageView from '@/views/mods/ModPageView.vue'
import ModOverlays from '../../ModOverlays.vue'
import ModBarButtons from '../ModBarButtons.vue'
import ModHomePage from '../ModHomePage.vue'
import ModPlaceCards from '../ModPlaceCards.vue'
import ModTabPage from '../ModTabPage.vue'

vi.hoisted(() => {
  const kept = new Map<string, string>()
  vi.stubGlobal('localStorage', {
    getItem: (key: string) => kept.get(key) ?? null, setItem: (key: string, value: string) => { kept.set(key, value) },
    removeItem: (key: string) => { kept.delete(key) }, clear: () => { kept.clear() },
  })
})
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }) }))

let calls: Array<{ cmd: string, args: Record<string, unknown> }> = []
interface Asked { id: number, modId: string, modName: string, operation: string, input: string }

const PREVIEW = 'com.example.preview'
const t = (key: string, args: unknown[] = []) => i18n.global.t(`mods.${key}`, args)
const text = () => document.body.textContent ?? ''
const until = (check: () => unknown) => vi.waitFor(() => { if (!check()) throw new Error(`${String(check)} ${JSON.stringify(calls.filter(({ cmd }) => cmd === 'mod_answer'))} ${dialog()?.textContent}`) }, { timeout: 4_000, interval: 10 })
const dialog = () => document.querySelector<HTMLElement>('.mod-dialog')

function press(label: string, within: ParentNode | null = document) {
  const nameOf = (button: HTMLElement) => button.getAttribute('aria-label') ?? button.textContent?.replace(/^[a-z_]+(?=[^a-z_])/, '')
  const found = [...within?.querySelectorAll<HTMLElement>('button, [role="menuitem"]') ?? []].find(button => nameOf(button)?.trim() === label)
  if (!found) throw new Error(`no button ${label}: ${within?.textContent}`)
  found.click()
}

describe('what a mod puts on the screen', () => {
  let app: App
  let router: Router
  const warnings: string[] = []
  const answers = () => calls.filter(({ cmd }) => cmd === 'mod_answer').map(({ args }) => JSON.parse(String(args.value ?? 'null')) as unknown)
  const played: string[] = []
  const stops: Array<() => void> = []
  let asking = new AbortController()

  async function start(shown: Component | null, props: Record<string, unknown> = {}, address = '/') {
    router = createRouter({ history: createWebHashHistory(), routes: [
      { path: '/mod/:modId/page/:page', name: 'mod-page', component: ModPageView },
      { path: '/settings', name: 'settings', component: { render: () => h('i', { class: 'settings' }) } },
      { path: '/', name: 'home', component: { render: () => h('i', { class: 'native-home' }) } },
    ] })
    app = createApp({ render: () => [shown ? h(shown, props) : h(RouterView), h(ModOverlays, { onShowPlayer: (page: string) => played.push(page) })] })
    const pinia = createPinia()
    setActivePinia(pinia)
    app.use(i18n).use(pinia).use(router)
    app.config.warnHandler = message => { warnings.push(message) }
    stops.push(installModScreen())
    const mods = useModsStore()
    await mods.connect('zh-CN')
    await router.push(address)
    app.mount(document.body.appendChild(document.createElement('div')))
    const { listen } = await import('@tauri-apps/api/event')
    await listen('mod-changed', () => void mods.refresh())
    await listen<Asked>('mod-request', ({ payload: { id, modId, modName, operation, input } }) => {
      runModOperation(operation, JSON.parse(input), { modId, modName, signal: asking.signal })
        .then(value => answerMod(id, value), (error: unknown) => refuseMod(id, toModFailure(error))).catch(() => {})
    })
  }

  beforeEach(async () => {
    vi.resetModules()
    warnings.length = 0
    played.length = 0
    calls = []
    asking = new AbortController()
    for (const name of ['IntersectionObserver', 'ResizeObserver']) vi.stubGlobal(name, class { observe() {} disconnect() {} unobserve() {} })
    i18n.global.locale.value = 'zh-CN'
    const { respondMods } = await import('@/dev/previewMods')
    mockWindows('main')
    mockIPC((cmd, args) => {
      calls.push({ cmd, args: args as Record<string, unknown> })
      return respondMods(cmd, args as Record<string, unknown>) ?? null
    }, { shouldMockEvents: true })
  })

  afterEach(() => {
    // 弹窗、权限询问和提示条不随组件收走，中途失败的用例会把它们留给下一个
    asking.abort()
    app.unmount()
    stops.splice(0).forEach(stop => stop())
    clearMocks()
    document.body.innerHTML = ''
    localStorage.clear()
  })

  const openGallery = async () => {
    await start(null, {}, `/mod/${PREVIEW}/page/gallery`)
    await until(() => text().includes('内容块样本'))
  }

  it('draws every kind of block and keeps quiet about it', async () => {
    await openGallery()
    expect(document.querySelectorAll('.page-list .row').length).toBe(5)
    expect(document.querySelectorAll('.page-songs .song').length).toBeGreaterThan(12)
    press('控件')
    await until(() => document.querySelector('.page-input textarea'))
    expect(text()).toContain(t('page_password_note', ['画廊']))
    expect(document.querySelectorAll('.page-control').length).toBe(3)
    for (const [tab, wanted] of [['图表', '.page-chart'], ['排版', '.page-view.stack'], ['文字', '.page-message.empty']]) {
      press(tab)
      await until(() => document.querySelector(wanted))
    }
    expect(warnings).toEqual([])
  })

  it('goes to another page and comes back to the same one', async () => {
    await openGallery()
    press('图表')
    await until(() => document.querySelector('.page-chart'))
    press('列表', document.querySelector('.page-pager'))
    await until(() => document.querySelector('.page-list'))
    press('图表')
    await until(() => document.querySelector('.page-chart'))
    openModTarget(PREVIEW, pageTarget('gallery', { about: true }))
    await until(() => text().includes('脚本里只有内容'))
    expect(router.currentRoute.value.query.with).toBeTruthy()
    const loads = calls.length
    press(i18n.global.t('common.back'))
    await until(() => document.querySelector('.page-chart'))
    expect(calls.slice(loads).some(({ args }) => args.method === 'page.load')).toBe(false)
  })

  it('answers a list, a form and a dialog with blocks', async () => {
    await openGallery()
    press('列表', document.querySelector('.page-hero'))
    await until(dialog)
    expect(dialog()?.textContent).toContain(t('dialog_from', ['画廊']))
    dialog()?.querySelectorAll<HTMLElement>('.option')[1].click()
    await until(() => answers().includes('深夜循环'))

    press('填一张表')
    await until(() => dialog()?.textContent?.includes('想听什么'))
    const options = () => [...dialog()?.querySelectorAll<HTMLElement>('.option') ?? []]
    expect(options()[0].getAttribute('aria-checked')).toBe('true')
    options()[0].click()
    await nextTick()
    const confirm = () => [...dialog()?.querySelectorAll<HTMLButtonElement>('.actions button') ?? []].find(button => button.textContent === '建好')
    expect(confirm()?.disabled).toBe(true)
    expect(dialog()?.textContent).toContain(t('dialog_pick_least', [1]))
    options()[2].click()
    await nextTick()
    confirm()?.click()
    await until(() => answers().some(answer => JSON.stringify(answer) === JSON.stringify({ name: '周末', pin: true, moods: ['现场'] })))

    // 表单收起来还要一会儿，它也有开关，等它走了才看得出内容块画好没有
    await until(() => !dialog())
    press('内容块')
    const save = () => [...dialog()?.querySelectorAll<HTMLButtonElement>('.actions button') ?? []].find(button => button.textContent === '保存')
    await until(() => dialog()?.querySelector('.page-control') && save()?.disabled === false)
    save()?.click()
    await until(() => answers().some(answer => JSON.stringify(answer).includes('"button":"保存"') && JSON.stringify(answer).includes('"level":60')))
    expect(warnings).toEqual([])
  })

  it('shows the progress, the snackbar and the full address of a link', async () => {
    await openGallery()
    press('文字')
    await until(() => document.querySelector('.page-message.empty'))
    press('进度')
    await until(() => dialog()?.textContent?.includes(t('progress_percent', [42])))
    press(i18n.global.t('common.cancel'), dialog())
    await until(() => !dialog())
    press('提示条')
    await until(() => document.querySelector('.mod-snackbar'))
    press('撤销')
    await until(() => !document.querySelector('.mod-snackbar'))
    press('打开网页')
    await until(() => dialog()?.textContent?.includes('https://example.com/guide?from=gallery'))
    press(i18n.global.t('common.cancel'), dialog())
    await until(() => !dialog())
    expect(calls.some(({ cmd }) => cmd === 'mod_open_page')).toBe(false)
  })

  it('asks for a permission in its own words and not too fast', async () => {
    await openGallery()
    press('文字')
    await until(() => document.querySelector('.page-message.empty'))
    press('要一项权限')
    await until(() => dialog()?.textContent?.includes(t('consent_by_app')))
    press(t('consent_agree'), dialog())
    await nextTick()
    expect(dialog()).not.toBeNull()
    await until(() => ![...dialog()?.querySelectorAll('button') ?? []].some(button => button.disabled))
    press(t('consent_agree'), dialog())
    await until(() => answers().includes('allow'))
  })

  it('puts buttons, cards and tabs where they belong', async () => {
    await start({ render: () => [h(ModBarButtons, { place: 'home.top' }), h(ModPlaceCards, { place: 'home' }), ...useModPlacesStore().tabs('library').map(tab => h(ModTabPage, { tab }))] })
    await until(() => document.querySelector('.mod-place-card') && document.querySelector('.mod-tab-page .page-hero'))
    expect(document.querySelector('.mod-bar-button .badge')?.textContent).toBe('3')
    expect(document.querySelector('.mod-place-card .from')?.textContent).toBe('画廊')
    press('画廊')
    await until(() => router.currentRoute.value.name === 'mod-page')
    expect(warnings).toEqual([])
  })

  it('leaves Home whenever the user wants', async () => {
    await start({ render: () => {
      const { homeMod, homePage } = useModPlacesStore()
      return homeMod && homePage ? h(ModHomePage, { modId: homeMod.manifest.id, target: homePage }) : h('i', { class: 'native-home' })
    } })
    expect(document.querySelector('.native-home')).not.toBeNull()
    await runModOperation('ui.show', { page: 'lyrics' }, { modId: PREVIEW, modName: '画廊', signal: new AbortController().signal })
    expect(played).toEqual(['lyrics'])
    const { chooseModHome } = await import('@/modules/mods/api')
    await chooseModHome(PREVIEW)
    await until(() => document.querySelector('.mod-home .page-hero'))
    press(t('home_from', ['画廊']))
    await until(() => text().includes(t('home_own')))
    press(t('home_settings'))
    await until(() => router.currentRoute.value.query.mod === PREVIEW)
    await useModPlacesStore().takeHomeBack()
    await until(() => document.querySelector('.native-home'))
    const undo = useToastStore().messages.find(({ action }) => action)?.action
    await undo?.handler()
    await until(() => document.querySelector('.mod-home'))
  })
})
