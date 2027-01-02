// @vitest-environment happy-dom
// 用浏览器预览里的假后端，把设置里的“模组”从头点到尾
import { clearMocks, mockIPC, mockWindows } from '@tauri-apps/api/mocks'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, h, type App } from 'vue'
import { createMemoryHistory, createRouter, type Router } from 'vue-router'
import i18n from '@/i18n'
import { useModsStore } from '@/stores/mods'
import { useModManageStore } from '@/stores/mods/manage'
import { modNavigation } from '@/stores/mods/screen/navigation'
import ModAccountRows from '../login/ModAccountRows.vue'
import ModLoginHost from '../login/ModLoginHost.vue'
import ModHaltNotice from '../ModHaltNotice.vue'
import ModHomeOwner from '../manage/ModHomeOwner.vue'
import ModSettingsSection from '../manage/ModSettingsSection.vue'

// Node 自带的 localStorage 没有指定文件时是空的
vi.hoisted(() => {
  const kept = new Map<string, string>()
  vi.stubGlobal('localStorage', {
    getItem: (key: string) => kept.get(key) ?? null, setItem: (key: string, value: string) => { kept.set(key, value) },
    removeItem: (key: string) => { kept.delete(key) }, clear: () => { kept.clear() },
  })
})
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }) }))

const t = (key: string, args: unknown[] = []) => i18n.global.t(`mods.${key}`, args)
const page = () => document.body.textContent ?? ''
const dialogs = () => [...document.querySelectorAll<HTMLElement>('.m3-dialog')]

function rowOf(title: string): HTMLElement {
  const found = [...document.querySelectorAll<HTMLElement>('.setting-card')]
    .find(card => card.querySelector('.setting-title')?.textContent?.trim().startsWith(title))
  if (!found) throw new Error(`no row ${title}: ${page()}`)
  return found
}

function press(label: string, within: ParentNode = document) {
  const found = [...within.querySelectorAll<HTMLButtonElement>('button')].find(button => button.textContent?.trim() === label)
  if (!found) throw new Error(`no button ${label}: ${within.textContent}`)
  found.click()
}

const open = (title: string) => rowOf(title).querySelector<HTMLButtonElement>('.mod-card-open')!.click()
const toggle = (title: string) => rowOf(title).querySelector<HTMLInputElement>('.m3-switch input')!
const until = (check: () => unknown) => vi.waitFor(() => { if (!check()) throw new Error(page()) }, { timeout: 4_000, interval: 10 })

async function flip(title: string, on: boolean) {
  const input = toggle(title)
  input.checked = on
  input.dispatchEvent(new Event('change'))
  await Promise.resolve()
}

describe('the mods page', () => {
  let app: App
  let router: Router

  async function start(address = '/settings?section=mods') {
    router = createRouter({ history: createMemoryHistory(), routes: [{ path: '/:all(.*)*', component: { render: () => null } }] })
    await router.push(address)
    app = createApp({ render: () => [h(ModSettingsSection), h(ModAccountRows), h(ModHomeOwner, null, { default: () => h('i', { class: 'native-home' }) }), h(ModLoginHost), h(ModHaltNotice)] })
    app.use(i18n).use(router)
    const pinia = createPinia()
    setActivePinia(pinia)
    app.use(pinia)
    const mods = useModsStore()
    await mods.connect('zh-CN')
    app.mount(document.body.appendChild(document.createElement('div')))
    const { listen } = await import('@tauri-apps/api/event')
    await listen('mod-changed', () => void mods.refresh())
  }

  beforeEach(async () => {
    vi.resetModules()
    i18n.global.locale.value = 'zh-CN'
    localStorage.setItem('preview:mod-halt-seen', '1')
    const { respondMods } = await import('@/dev/previewMods')
    mockWindows('main')
    mockIPC((cmd, args) => respondMods(cmd, args as Record<string, unknown>) ?? null, { shouldMockEvents: true })
  })

  afterEach(() => {
    app.unmount()
    clearMocks()
    document.body.innerHTML = ''
    localStorage.clear()
  })

  it('lists what is installed and what comes with the app', async () => {
    await start()
    const text = page()
    expect(text.indexOf('画廊')).toBeLessThan(text.indexOf(t('section_bundled')))
    expect(text.indexOf('落樱')).toBeGreaterThan(text.indexOf(t('section_bundled')))
    expect(text).not.toContain('示例脚本')
    expect(rowOf('坏掉的闹钟').textContent).toContain(t('status_halted'))
    await flip('落樱', true)
    await until(() => useModsStore().find('neri.sakura')?.enabled)
  })

  it('installs a file after showing its permissions', async () => {
    await start()
    press(t('install_choose'))
    await until(() => dialogs()[0]?.textContent?.includes('桌面时钟'))
    const [dialog] = dialogs()
    expect(dialog.textContent).toContain(t('confirm_notice'))
    expect(dialog.textContent).toContain(t('hosts_any'))
    expect(dialog.textContent).toContain(t('skipped_files', ['notes/readme.psd']))
    expect(toggle(t('permission_history_read')).checked).toBe(false)
    expect(toggle(t('permission_page')).checked).toBe(true)
    await flip(t('permission_bar'), false)
    press(t('action_install'), dialog)
    await until(() => page().includes(t('permissions_ordinary')) && useModManageStore().openedId === 'com.example.clock')
    const { grants } = useModsStore().find('com.example.clock')!
    expect(grants).toContain('ui.page')
    expect(grants).not.toContain('ui.bar')
    expect(grants).not.toContain('network')
  })

  it('keeps the link dialog open with the reason', async () => {
    await start()
    press(t('install_enter'))
    await until(() => dialogs().length)
    const input = dialogs()[0].querySelector('input')!
    const fill = async (value: string) => { input.value = value; input.dispatchEvent(new Event('input')); await Promise.resolve() }
    await fill('http://a.example')
    press(t('url_load'))
    await until(() => dialogs()[0].textContent?.includes(t('url_must_be_https')))
    await fill('https://broken.example/mod.js')
    press(t('url_load'))
    await until(() => dialogs()[0].textContent?.includes(t('problem_name')))
  })

  it('marks what an update asks for and keeps the rest', async () => {
    await start('/settings?section=mods&mod=com.example.music')
    await until(() => page().includes(t('check_update')))
    await until(() => router.currentRoute.value.query.mod === undefined)
    expect(router.currentRoute.value.query).toEqual({ section: 'mods' })
    open(t('check_update'))
    await until(() => dialogs()[0]?.textContent?.includes(t('new_hosts', ['stats.example.com'])))
    const [dialog] = dialogs()
    const inputs = [...dialog.querySelectorAll<HTMLInputElement>('.m3-switch input')]
    expect(inputs.filter(input => !input.disabled)).toHaveLength(2)
    press(t('action_update'), dialog)
    await until(() => useModsStore().find('com.example.music')?.manifest.version === '2.1.0')
    expect(useModsStore().find('com.example.music')?.grants).not.toContain('history.read')
  })

  it('changes settings, permissions and muted questions in the details', async () => {
    await start()
    open('画廊')
    await until(() => page().includes(t('settings_title')) && rowOf('页面标题').querySelector('input')?.value === '我的画廊')
    const title = rowOf('页面标题').querySelector('input')!
    title.value = 'fail'
    title.dispatchEvent(new Event('change'))
    await until(() => title.value === '我的画廊')
    await flip('紧凑排列', true)
    await until(() => useModsStore().find('com.example.preview')?.settingsRevision === 1)
    expect(toggle('紧凑排列').checked).toBe(true)
    await flip(t('permission_dialog'), false)
    await until(() => !useModsStore().find('com.example.preview')?.grants.includes('ui.dialog'))
    press(t('muted_restore'))
    await until(() => useModsStore().find('com.example.preview')?.muted.length === 1)
    open(t('logs'))
    await until(() => dialogs()[0]?.textContent?.includes('compact = true'))
  })

  it('opens the pages of a mod from its details, except the hidden ones', async () => {
    const openPage = vi.fn()
    modNavigation.value = { openPage, showPlayer: vi.fn(), openModSettings: vi.fn() }
    await start('/settings?section=mods&mod=com.example.preview')
    await until(() => page().includes('没有图标的一页'))
    expect(page()).not.toContain('只给卡片用的一页')
    open('没有图标的一页')
    expect(openPage).toHaveBeenCalledWith('com.example.preview', expect.objectContaining({ page: 'plain', params: {} }))
    await flip(t('permission_page'), false)
    await until(() => !page().includes('没有图标的一页'))
    modNavigation.value = null
  })

  it('clears data and uninstalls only after asking', async () => {
    await start('/settings?section=mods&mod=com.example.preview')
    await until(() => rowOf(t('storage')).querySelector('.mod-button'))
    rowOf(t('storage')).querySelector<HTMLButtonElement>('.mod-button')!.click()
    await until(() => dialogs().length)
    press(i18n.global.t('common.clear'), dialogs()[0])
    await until(() => page().includes(t('storage_empty')))
    open(t('uninstall'))
    await until(() => dialogs().some(dialog => dialog.textContent?.includes(t('uninstall_title', ['画廊']))))
    expect(useModsStore().find('com.example.preview')).not.toBeNull()
    press(t('uninstall'), dialogs().find(dialog => dialog.textContent?.includes(t('uninstall_message')))!)
    await until(() => page().includes(t('section_installed')) && !useModsStore().find('com.example.preview'))
  })

  it('manages LX scripts on the page of their host', async () => {
    await start()
    open(t('kind_lx'))
    await until(() => page().includes('示例脚本'))
    await flip(t('lx_always'), true)
    await until(() => useModsStore().find('neri.lx')?.lxMode === 'always')
    await flip(t('kind_lx'), false)
    await until(() => !useModsStore().find('lx.example-script')?.running)
    open('示例脚本')
    await until(() => page().includes(t('not_running_host', ['洛雪音源'])))
    press(`arrow_back${i18n.global.t('common.back')}`)
    await until(() => page().includes(t('scripts_title')))
  })

  it('signs in with a form', async () => {
    await start()
    press(t('login_again'))
    await until(() => dialogs().length)
    press(t('login_way_form'), dialogs()[0])
    await until(() => dialogs()[0].querySelectorAll('input').length === 3)
    const inputs = [...dialogs()[0].querySelectorAll('input')]
    expect(inputs[2].type).toBe('password')
    const fill = (values: string[]) => values.forEach((value, index) => {
      inputs[index].value = value
      inputs[index].dispatchEvent(new Event('input'))
    })
    fill(['', '阿青', 'wrong'])
    press(t('login'), dialogs()[0])
    await until(() => dialogs()[0].textContent?.includes(t('login_bad_server')))
    fill(['nas.example.com:8080', '阿青', 'wrong'])
    press(t('login'), dialogs()[0])
    await until(() => dialogs()[0].textContent?.includes('账号或者密码不对'))
    fill(['nas.example.com:8080', '阿青', 'right'])
    press(t('login'), dialogs()[0])
    await until(() => useModsStore().find('com.example.music')?.accountName === '阿青' && !dialogs().length)
    expect(useModsStore().find('com.example.music')?.serverHosts).toEqual(['nas.example.com:8080'])
  })

  it('signs in on a web page the user confirms, or with a code', async () => {
    await start()
    useModManageStore().signIn('com.example.music')
    await until(() => dialogs().length)
    press(t('login_web_open'), dialogs()[0])
    await until(() => dialogs()[0].textContent?.includes(t('login_web_waiting')))
    press(t('login_web_done'), dialogs()[0])
    await until(() => !dialogs().length)
    expect(useModsStore().find('com.example.music')?.accountExpired).toBe(false)

    useModManageStore().signIn('com.example.music')
    await until(() => dialogs().length)
    press(t('login_way_qr'), dialogs()[0])
    await until(() => dialogs()[0].querySelector('.mod-qr path')?.getAttribute('d')?.startsWith('M0 0h7'))
  })

  it('hands the home page to a mod and back', async () => {
    await start()
    expect(document.querySelector('.mod-home-idle')).toBeNull()
    document.querySelector<HTMLButtonElement>('.mod-home-rows .mod-card-open')!.click()
    await until(() => document.querySelector('.mod-home-idle .native-home'))
    open(t('home_own'))
    await until(() => !document.querySelector('.mod-home-idle') && document.querySelector('.native-home'))
  })

  it('tells once that the app stopped a mod', async () => {
    localStorage.clear()
    await start()
    await until(() => dialogs()[0]?.textContent?.includes(t('halt_title', ['坏掉的闹钟'])))
    press(t('halt_close'))
    await until(() => !dialogs().length)
    await until(() => !useModsStore().find('com.example.broken')?.haltNews)
  })
})
