import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { modOf } from '@/modules/mods/__tests__/fixtures'
import type { ModAction } from '@/modules/mods/source/answers'

const invoke = vi.hoisted(() => {
  vi.stubGlobal('localStorage', { getItem: () => null, setItem() {}, removeItem() {} })
  vi.stubGlobal('navigator', { language: 'zh-CN' })
  return vi.fn()
})
vi.mock('@tauri-apps/api/core', () => ({ invoke, isTauri: () => true }))

const { failureAction } = await import('@/stores/mods/app/gates')
const { useModsStore } = await import('@/stores/mods')
const { useModManageStore } = await import('@/stores/mods/manage')
const { openModActions } = await import('../actions')
const { modDialogs } = await import('../dialogs')
const { modNavigation } = await import('../navigation')

const MOD = 'com.example.test'
const press = (action: Partial<ModAction>) => failureAction({ modId: MOD, title: null, ...action })!.action!

describe('the button of a mod next to a message', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    invoke.mockReset().mockResolvedValue(null)
    useModsStore().mods = [modOf({ allowed: ['source', 'ui.page'], contributions: { source: { name: '平台', methods: [], login: { kind: 'web' } } } as never })]
    openModActions()
  })

  it('opens a page of the mod', () => {
    const openPage = vi.fn()
    modNavigation.value = { openPage, showPlayer: vi.fn(), openModSettings: vi.fn() }
    const button = press({ title: '开通会员', page: 'vip', params: { from: 'song' } })
    expect(button.label).toBe('开通会员')
    button.handler()
    expect(openPage).toHaveBeenCalledWith(MOD, expect.objectContaining({ page: 'vip', params: { from: 'song' } }))
    modNavigation.value = null
  })

  it('shows the whole address before it opens a web page', async () => {
    press({ url: 'https://m.example/vip' }).handler()
    const [question] = modDialogs.open.value
    expect(question.content).toMatchObject({ modName: 'Test', dialog: { message: 'https://m.example/vip' } })
    expect(invoke).not.toHaveBeenCalled()
    question.reply(true)
    await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith('mod_open_page', { url: 'https://m.example/vip' }))
  })

  it('starts the login, but not for a mod that was turned off meanwhile', () => {
    const button = press({ login: true })
    useModsStore().mods = [modOf({ over: { running: false } })]
    button.handler()
    expect(useModManageStore().signingIn).toBeFalsy()
    useModsStore().mods = [modOf({ allowed: ['source'], contributions: { source: { name: '平台', methods: [], login: { kind: 'web' } } } as never })]
    button.handler()
    expect(useModManageStore().signingIn).toBeTruthy()
  })
})
