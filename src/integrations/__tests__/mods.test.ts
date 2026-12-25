import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { registerModOperations } from '@/modules/mods/host'

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(), listeners: new Map<string, (event: { payload: unknown }) => void>(), stopped: [] as string[],
}))
vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke, isTauri: () => true }))
vi.mock('@tauri-apps/api/event', () => ({
  listen: async (name: string, handler: (event: { payload: unknown }) => void) => {
    mocks.listeners.set(name, handler)
    return () => { mocks.stopped.push(name) }
  },
}))
vi.mock('@/i18n', async () => ({ default: { global: { locale: (await import('vue')).ref('zh-CN') } } }))
vi.mock('@/stores/mods/screen', () => ({ installModScreen: () => () => { mocks.stopped.push('screen') } }))
vi.mock('@/stores/mods/look', () => ({ installModLook: () => () => {} }))
vi.mock('@/stores/mods/music', () => ({ installModMusic: () => () => {} }))
vi.mock('@/stores/mods/accountSync', () => ({ installModAccountSync: () => () => {} }))
vi.mock('@/stores/mods/app', () => ({ installModApp: () => () => {} }))

const { installMods } = await import('@/integrations/mods')
const request = (operation: string, input: unknown, id = 1) =>
  mocks.listeners.get('mod-request')!({ payload: { id, modId: 'a.b', modName: 'A', operation, input: JSON.stringify(input) } })
const answers = () => mocks.invoke.mock.calls.filter(([command]) => command === 'mod_answer').map(([, args]) => args as unknown)

describe('mods in the main window', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    mocks.invoke.mockReset().mockResolvedValue([])
    mocks.listeners.clear()
    mocks.stopped.length = 0
  })

  it('answers what mods ask and says why when it cannot', async () => {
    const stop = await installMods()
    const unregister = registerModOperations({ 'test.twice': ({ value }) => Number(value) * 2 })
    request('test.twice', { value: 4 })
    request('test.unknown', null, 2)
    await vi.waitFor(() => expect(answers()).toHaveLength(2))
    expect(answers()).toContainEqual({ id: 1, value: '8' })
    expect(answers()).toContainEqual({ id: 2, refusal: { message: expect.stringContaining('test.unknown') as string, code: null } })
    unregister()
    stop()
    expect(mocks.stopped).toEqual(expect.arrayContaining(['screen', 'mod-request', 'mod-cancel', 'mod-changed']))
  })

  it('gives no answer to a question the mod has taken back', async () => {
    await installMods()
    let finish = () => {}
    let aborted = false
    const unregister = registerModOperations({
      'test.wait': (_, { signal }) => new Promise<void>(resolve => {
        finish = resolve
        signal.addEventListener('abort', () => { aborted = true })
      }),
    })
    request('test.wait', null)
    mocks.listeners.get('mod-cancel')!({ payload: 1 })
    expect(aborted).toBe(true)
    finish()
    await new Promise(resolve => setTimeout(resolve))
    expect(answers()).toEqual([])
    unregister()
  })

  it('reads the list again when something changed', async () => {
    await installMods()
    mocks.listeners.get('mod-changed')!({ payload: null })
    expect(mocks.invoke).toHaveBeenCalledWith('mod_list')
  })
})
