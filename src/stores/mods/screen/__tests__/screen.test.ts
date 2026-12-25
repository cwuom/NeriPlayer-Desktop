// @vitest-environment happy-dom
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { modOf } from '@/modules/mods/__tests__/fixtures'
import { ModFailure } from '@/modules/mods/failure'
import { pageTarget } from '@/modules/mods/page/reader'
import type { InstalledMod, ModContributions } from '@/modules/mods/types'
import { createInvokeRouter, deferred } from '@/stores/__tests__/storeTestUtils'

const mocks = vi.hoisted(() => ({ router: null as ReturnType<typeof createInvokeRouter> | null, copy: vi.fn() }))
vi.hoisted(() => {
  vi.stubGlobal('localStorage', { getItem: () => null, setItem() {}, removeItem() {}, clear() {} })
})
vi.mock('@tauri-apps/api/core', () => ({ invoke: (command: string, args?: Record<string, unknown>) => mocks.router!.invoke(command, args) }))
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }) }))
vi.mock('@/utils/clipboard', () => ({ writeClipboardText: mocks.copy }))

const { runModOperation } = await import('@/modules/mods/host')
const { useModsStore } = await import('@/stores/mods')
const { useModPlacesStore } = await import('@/stores/mods/places')
const { installModScreen, modNavigation } = await import('@/stores/mods/screen')
const { useToastStore } = await import('@/stores/toast')
const { modConsents, modDialogs, modProgresses } = await import('../dialogs')
const { leaveDialog } = await import('../navigation')
const { modSnackbar } = await import('../notices')
const { closeKeptPages, keepModPage, OpenedModPage, takeModPage, tellPressFailure } = await import('../pages')

const ID = 'com.example.test'
const MAIN = pageTarget('main')
const pageSpec = { id: 'main', title: '主页', icon: null, description: '', inset: 200, refreshOnShow: false } as unknown as ModContributions['pages'][number]
const withPage = (over: Partial<InstalledMod> = {}, contributions: Partial<ModContributions> = {}) =>
  modOf({ id: ID, allowed: ['ui.page', 'network'], contributions: { pages: [pageSpec], ...contributions }, over })
const settle = async () => { for (let turn = 0; turn < 30; turn++) await Promise.resolve() }

describe('what mods ask the screen for', () => {
  let router: ReturnType<typeof createInvokeRouter>
  let stop: () => void
  const ask = (operation: string, input: unknown = {}, signal = new AbortController().signal) =>
    runModOperation(operation, input, { modId: ID, modName: '测试', signal })
  const answerTo = (method: string, answer: () => unknown) => {
    router.on('mod_call', args => JSON.stringify(args?.method === method ? answer() : null))
  }
  const install = (...list: InstalledMod[]) => { useModsStore().mods = list }
  const sent = (command: string) => router.calls.filter(call => call.command === command).map(call => call.args)

  beforeEach(() => {
    router = createInvokeRouter()
    mocks.router = router
    mocks.copy.mockReset().mockResolvedValue(undefined)
    setActivePinia(createPinia())
    stop = installModScreen()
    install(withPage())
  })
  afterEach(() => {
    stop()
    modNavigation.value = null
    leaveDialog.value = null
    vi.useRealTimers()
  })

  it('opens pages it knows and closes a dialog on the way', async () => {
    const openPage = vi.fn()
    const showPlayer = vi.fn()
    modNavigation.value = { openPage, showPlayer, openModSettings: vi.fn() }
    leaveDialog.value = { modId: ID, close: vi.fn() }
    await ask('ui.openPage', { page: 'main', params: { a: 1 } })
    expect(leaveDialog.value.close).toHaveBeenCalledOnce()
    expect(openPage).toHaveBeenCalledWith(ID, expect.objectContaining({ page: 'main', params: { a: 1 } }))
    await expect(ask('ui.openPage', { page: 'other' })).rejects.toThrow('there is no page other')
    await expect(ask('ui.openPage', {})).rejects.toThrow('openPage needs')
    await ask('ui.show', { page: 'queue' })
    expect(showPlayer).toHaveBeenCalledWith('queue')
    await expect(ask('ui.show', { page: 'desktop' })).rejects.toThrow('unknown page: desktop')
  })

  it('copies, says who did it and tells when it could not', async () => {
    const toasts = useToastStore()
    await ask('ui.toast', { message: 'x'.repeat(400) })
    expect(toasts.messages[0].text).toBe(`测试: ${'x'.repeat(200)}`)
    await ask('ui.share', { text: '一段话' })
    expect(mocks.copy).toHaveBeenCalledWith('一段话')
    mocks.copy.mockRejectedValue(new Error('no'))
    await expect(ask('ui.copy', { text: '一段话' })).rejects.toThrow('clipboard')
    await expect(ask('ui.sound', { kind: '../x', data: 'AA' })).rejects.toThrow('cannot play')
  })

  it('shows one snackbar after another', async () => {
    const first = ask('ui.snackbar', { text: '同一句', action: '撤销' })
    const second = ask('ui.snackbar', { text: '同一句' })
    await vi.waitFor(() => expect(modSnackbar.value).not.toBeNull())
    const shown = modSnackbar.value!
    shown.finish('action')
    await expect(first).resolves.toBe('action')
    await vi.waitFor(() => expect(modSnackbar.value).not.toBeNull())
    expect(modSnackbar.value!.id).not.toBe(shown.id)
    modSnackbar.value!.finish('timeout')
    await expect(second).resolves.toBe('timeout')
  })

  it('opens an address only after a yes', async () => {
    await expect(ask('ui.open', { url: 'file:///etc/passwd' })).rejects.toThrow('only http and https')
    const no = ask('ui.open', { url: 'https://example.com/a?b=c' })
    expect(modDialogs.open.value[0].content.dialog.message).toBe('https://example.com/a?b=c')
    modDialogs.open.value[0].reply(null)
    await expect(no).resolves.toBe(false)
    expect(sent('mod_open_page')).toEqual([])
    router.on('mod_open_page', () => null)
    const yes = ask('ui.open', { url: 'https://example.com/a?b=c' })
    modDialogs.open.value[0].reply(true)
    await expect(yes).resolves.toBe(true)
    expect(sent('mod_open_page')).toEqual([{ url: 'https://example.com/a?b=c' }])
  })

  it('takes a dialog away when nobody waits for it any more', async () => {
    const waiting = new AbortController()
    void ask('ui.dialog', { title: '问一下', confirm: '好' }, waiting.signal).catch(() => {})
    await vi.waitFor(() => expect(modDialogs.open.value).toHaveLength(1))
    waiting.abort()
    await vi.waitFor(() => expect(modDialogs.open.value).toHaveLength(0))
    install()
    await expect(ask('ui.dialog', { title: '问一下' })).rejects.toThrow('not running')
  })

  it('keeps the progress that arrived before its window', async () => {
    await expect(ask('ui.progress.update', { handle: 'a', value: 0.5 })).resolves.toBe(false)
    const cancelled = ask('ui.progress', { handle: 'a', title: '整理', value: 0.1 })
    await vi.waitFor(() => expect(modProgresses.value).toHaveLength(1))
    expect(modProgresses.value[0].step.value).toBe(0.5)
    await expect(ask('ui.progress.update', { handle: 'a', message: '快好了' })).resolves.toBe(true)
    expect(modProgresses.value[0].step).toMatchObject({ value: 0.5, message: '快好了' })
    await expect(ask('ui.progress.update', { handle: 'a', value: 'x' })).rejects.toThrow()
    modProgresses.value[0].cancel()
    await expect(cancelled).resolves.toBe(true)
    const over = new AbortController()
    const closed = ask('ui.progress', { handle: 'b', title: '整理' }, over.signal)
    await vi.waitFor(() => expect(modProgresses.value).toHaveLength(1))
    over.abort()
    expect(modProgresses.value).toEqual([])
    // 不结束的话，后端来的这次请求就一直占着
    await expect(closed).resolves.toBe(false)
    await expect(ask('ui.progress', { handle: 'c', title: '整理' }, over.signal)).resolves.toBe(false)
    expect(modProgresses.value).toEqual([])
  })

  it('takes silence for a no when asking for a permission', async () => {
    vi.useFakeTimers()
    install(modOf({ id: ID, over: { manifest: { ...withPage().manifest, permissions: ['library.read'] } } }))
    const answer = ask('app.consent', { permission: 'library.read', setting: null, reason: '', canMute: false })
    await settle()
    expect(modConsents.open.value[0].content.canMute).toBe(false)
    await vi.advanceTimersByTimeAsync(60_000)
    await expect(answer).resolves.toBe('deny')
  })

  it('loads a page, shows an edit at once and takes it back when the script fails', async () => {
    const saving = deferred<unknown>()
    let revision = 0
    const saves = vi.fn(() => saving.promise)
    router.on('mod_tapped', saves)
    router.on('mod_call', () => JSON.stringify({ revision: ++revision, title: '新标题', blocks: [{ type: 'switch', id: 'on', title: '开关', value: false, onChange: { '@': 1 } }] }))
    const page = new OpenedModPage({ modId: ID, target: MAIN })
    await vi.waitFor(() => expect(page.state.value.blocks).toHaveLength(1))
    expect([page.state.value.title, page.inset]).toEqual(['新标题', 64])
    expect(sent('mod_set_busy').pop()).toEqual({ modIds: [ID] })
    const { key } = page.state.value.blocks![0]
    page.change(key, true)
    expect(page.state.value.blocks![0]).toMatchObject({ value: true })
    await vi.waitFor(() => expect(saves).toHaveBeenCalledOnce())
    saving.reject(new Error('no'))
    await vi.waitFor(() => expect(page.state.value.blocks![0]).toMatchObject({ value: false }))
    expect(useToastStore().messages).toHaveLength(1)
    page.close()
    expect(sent('mod_set_busy').pop()).toEqual({ modIds: [] })
  })

  it('keeps a page for the way back and notices when its mod is gone', async () => {
    answerTo('page.load', () => ({ revision: 1, blocks: [] }))
    const link = { modId: ID, target: MAIN }
    const page = takeModPage('visit', link)
    keepModPage('visit', page)
    expect(takeModPage('visit', link)).toBe(page)
    vi.useFakeTimers()
    install()
    await vi.advanceTimersByTimeAsync(1_500)
    expect(page.available.value).toBe(false)
    keepModPage('visit', page)
    const next = takeModPage('visit', link)
    expect(next).not.toBe(page)
    next.close()
  })

  it('keeps a dozen pages at most, the ones seen last', () => {
    answerTo('page.load', () => ({ revision: 1, blocks: [] }))
    const link = { modId: ID, target: MAIN }
    const pages = Array.from({ length: 13 }, (_, index) => {
      const page = new OpenedModPage(link)
      keepModPage(`visit ${index}`, page)
      return page
    })
    expect(takeModPage('visit 12', link)).toBe(pages[12])
    const again = takeModPage('visit 0', link)
    expect(again).not.toBe(pages[0])
    again.close()
    pages[12].close()
    closeKeptPages()
  })

  it('says in plain words why a tap did nothing, but not after a no', () => {
    const toasts = useToastStore()
    tellPressFailure(ID, new ModFailure('no', 'declined'))
    expect(toasts.messages).toEqual([])
    tellPressFailure(ID, new Error('x is not a function'))
    expect(toasts.messages[0].text).toContain('Test')
    expect(toasts.messages[0].text).not.toContain('not a function')
    install()
    tellPressFailure(ID, new Error('x'))
    expect(toasts.messages[1].text).toContain(ID)
  })

  it('plays one short sound at a time', async () => {
    const made: FakeAudio[] = []
    class FakeAudio extends EventTarget {
      volume = 1
      duration = 1
      src = ''
      pause = vi.fn()
      play = vi.fn(async () => {})
      constructor() {
        super()
        made.push(this)
      }
    }
    vi.stubGlobal('Audio', FakeAudio)
    const sound = (event: string, over: object = {}) => {
      const played = ask('ui.sound', { kind: 'mp3', data: 'AA', volume: 0.3 })
      Object.assign(made.at(-1)!, over).dispatchEvent(new Event(event))
      return played
    }
    await expect(sound('loadedmetadata')).resolves.toBe(true)
    expect(made[0]).toMatchObject({ volume: 0.3, src: 'data:audio/mpeg;base64,AA' })
    await expect(sound('loadedmetadata', { play: async () => { throw new Error('not allowed') } })).resolves.toBe(false)
    expect(made[0].pause).toHaveBeenCalledOnce()
    await expect(sound('loadedmetadata', { duration: 99 })).rejects.toThrow('longer than')
    await expect(sound('error')).rejects.toThrow('cannot play the sound')
    // 太长的那个没有响，前面的不用停
    expect(made[1].pause).not.toHaveBeenCalled()
  })

  it('orders Home the way the chosen mod says', async () => {
    const home = (over: object) => withPage({ homeTurn: 2, allowed: ['ui.home'] }, { home: { page: null, order: ['b'], hidden: ['c'], ...over } as unknown as ModContributions['home'] })
    router.on('mod_report', () => null)
    install()
    const places = useModPlacesStore()
    expect(places.arrange(['a', 'b', 'c'])).toEqual(['a', 'b', 'c'])
    install(home({}))
    await settle()
    expect(places.arrange(['a', 'b', 'c'])).toEqual(['b', 'a'])
    install(home({ hidden: ['a', 'b', 'c'] }))
    await settle()
    expect(places.arrange(['a', 'b', 'c'])).toEqual(['b', 'a', 'c'])
    places.arrange(['a', 'b', 'c'])
    expect(sent('mod_report')).toHaveLength(1)
    await expect(ask('ui.homeSections')).resolves.toEqual(expect.arrayContaining([expect.objectContaining({ visible: expect.any(Boolean) as boolean })]))
  })
})
