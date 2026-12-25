import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import * as api from '@/modules/mods/api'
import { modOf } from '@/modules/mods/__tests__/fixtures'
import { declined } from '@/modules/mods/failure'
import type { ModPreview } from '@/modules/mods/types'
import { useToastStore } from '../../toast'
import { useModsStore } from '../index'
import { useModManageStore } from '../manage'

const dialog = vi.hoisted(() => ({ open: vi.fn(), save: vi.fn() }))
vi.mock('@tauri-apps/plugin-dialog', () => dialog)
vi.mock('@/i18n', () => ({ default: { global: { t: (key: string) => key } } }))
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }) }))
vi.mock('@/modules/mods/api', async original => ({
  ...await original<typeof api>(),
  listMods: vi.fn(() => Promise.resolve([])), inspectMod: vi.fn(), discardMod: vi.fn(() => Promise.resolve()), installMod: vi.fn(),
  setModEnabled: vi.fn(), uninstallMod: vi.fn(), exportNameOfMod: vi.fn(), exportMod: vi.fn(), disableAllMods: vi.fn(),
  clearModStorage: vi.fn(), setModQuality: vi.fn(), modHaltsSeen: vi.fn(),
}))

const mocked = vi.mocked(api)
const mod = modOf()

const previewOf = (over: Partial<ModPreview> = {}): ModPreview => ({
  manifest: mod.manifest, sha256: 'abc', files: [], sizeBytes: 1, skipped: [], installedVersion: null, unchanged: false,
  needsConsent: true, newPermissions: [], newHosts: [], granted: [], ...over,
})

function stores(mods = [mod]) {
  useModsStore().mods = mods
  const toast = useToastStore()
  return { manage: useModManageStore(), said: () => toast.messages.map(({ type, text }) => [type, text]) }
}

beforeEach(() => {
  vi.clearAllMocks()
  setActivePinia(createPinia())
})

describe('installing mods', () => {
  it('shows what was opened and installs it with the chosen permissions', async () => {
    const { manage, said } = stores()
    mocked.inspectMod.mockResolvedValue(previewOf())
    mocked.installMod.mockResolvedValue(mod)
    expect(await manage.inspect({ type: 'url', value: 'https://a.example' })).toBeNull()
    expect(manage.preview?.sha256).toBe('abc')
    await manage.install(['ui.page'])
    expect(mocked.installMod).toHaveBeenCalledWith('abc', ['ui.page'])
    expect([manage.preview, manage.openedId, manage.busy]).toEqual([null, mod.manifest.id, false])
    expect(said()[0][0]).toBe('success')
  })

  it('stays on the list for LX scripts and warns when a mod fails at once', async () => {
    const { manage, said } = stores()
    mocked.inspectMod.mockResolvedValue(previewOf())
    mocked.installMod.mockResolvedValue({ ...mod, halt: 'faulty', manifest: { ...mod.manifest, kind: 'lx' } })
    await manage.inspect({ type: 'text', value: 'x' })
    await manage.install([])
    expect(manage.openedId).toBeNull()
    expect(said()[0][0]).toBe('error')
  })

  it('returns the reason when a mod cannot be opened', async () => {
    const { manage, said } = stores()
    mocked.inspectMod.mockRejectedValue({ problem: 'missingName', detail: '' })
    expect((await manage.inspect({ type: 'text', value: 'x' }))?.key).toBe('mods.problem_name')
    expect(said()).toEqual([])
    await manage.openPath('/a.js')
    expect(said()).toHaveLength(1)
  })

  it('opens the chosen file, and nothing when the user cancels', async () => {
    const { manage } = stores()
    mocked.inspectMod.mockResolvedValue(previewOf())
    dialog.open.mockResolvedValueOnce(null).mockResolvedValueOnce('/a.zip')
    await manage.chooseFile()
    expect(mocked.inspectMod).not.toHaveBeenCalled()
    await manage.chooseFile()
    expect(mocked.inspectMod).toHaveBeenCalledWith({ type: 'path', value: '/a.zip' })
  })

  it('does one thing at a time', async () => {
    const { manage } = stores()
    let finish!: (preview: ModPreview) => void
    mocked.inspectMod.mockReturnValue(new Promise(resolve => { finish = resolve }))
    const first = manage.inspect({ type: 'url', value: 'a' })
    await manage.inspect({ type: 'url', value: 'b' })
    finish(previewOf())
    await first
    expect(mocked.inspectMod).toHaveBeenCalledTimes(1)
  })

  it('drops the opened mod when the user cancels', async () => {
    const { manage } = stores()
    manage.cancelInstall()
    expect(mocked.discardMod).not.toHaveBeenCalled()
    mocked.inspectMod.mockResolvedValue(previewOf())
    await manage.inspect({ type: 'url', value: 'a' })
    manage.cancelInstall()
    expect(manage.preview).toBeNull()
    expect(mocked.discardMod).toHaveBeenCalledOnce()
    await manage.install([])
    expect(mocked.installMod).not.toHaveBeenCalled()
  })
})

describe('updating mods', () => {
  it('asks again before a newer version', async () => {
    const { manage } = stores()
    mocked.inspectMod.mockResolvedValue(previewOf({ installedVersion: '1.0.0' }))
    await manage.checkUpdate(mod)
    expect(manage.preview).not.toBeNull()
    expect(mocked.discardMod).not.toHaveBeenCalled()
  })

  it.each([
    [previewOf({ unchanged: true }), 'info'],
    [previewOf({ manifest: { ...mod.manifest, id: 'com.example.other' } }), 'error'],
  ])('installs neither the same version nor another mod', async (found, type) => {
    const { manage, said } = stores()
    mocked.inspectMod.mockResolvedValue(found)
    await manage.checkUpdate(mod)
    expect(manage.preview).toBeNull()
    expect(mocked.discardMod).toHaveBeenCalledOnce()
    expect(said()[0][0]).toBe(type)
  })
})

describe('managing mods', () => {
  it('says why something did not work, unless the user refused it', async () => {
    const { manage, said } = stores()
    mocked.setModEnabled.mockRejectedValueOnce(new Error('no')).mockRejectedValueOnce(declined()).mockResolvedValueOnce()
    expect(await manage.setEnabled('a', true)).toBe(false)
    expect(await manage.setEnabled('a', true)).toBe(false)
    expect(await manage.setEnabled('a', true)).toBe(true)
    expect(said()).toHaveLength(1)
  })

  it('closes the page of an uninstalled mod, and keeps it when that failed', async () => {
    const { manage } = stores()
    manage.openedId = mod.manifest.id
    mocked.uninstallMod.mockRejectedValueOnce(new Error('no')).mockResolvedValue()
    await manage.uninstall(mod)
    expect(manage.openedId).toBe(mod.manifest.id)
    await manage.uninstall(mod)
    expect(manage.openedId).toBeNull()
  })

  it('exports to the chosen place only', async () => {
    const { manage } = stores()
    mocked.exportNameOfMod.mockResolvedValue('a-1.zip')
    dialog.save.mockResolvedValueOnce(null).mockResolvedValueOnce('/a-1.zip')
    await manage.exportTo('a')
    expect(mocked.exportMod).not.toHaveBeenCalled()
    await manage.exportTo('a')
    expect(mocked.exportMod).toHaveBeenCalledWith('a', '/a-1.zip')
    expect(dialog.save.mock.calls[0][0]).toMatchObject({ defaultPath: 'a-1.zip', filters: [{ extensions: ['zip'] }] })
  })

  it('goes back to the quality of the app with an empty choice', async () => {
    const { manage } = stores()
    await manage.chooseQuality('a', true, '')
    await manage.chooseQuality('a', false, 'high')
    expect(mocked.setModQuality.mock.calls).toEqual([['a', true, null], ['a', false, 'high']])
  })

  it('reports cleared data and disabled mods once done', async () => {
    const { manage, said } = stores()
    mocked.clearModStorage.mockRejectedValueOnce(new Error('no')).mockResolvedValue()
    expect([await manage.clearStorage('a'), await manage.clearStorage('a')]).toEqual([false, true])
    await manage.disableAll()
    expect(said().map(([type]) => type)).toEqual(['error', 'success', 'success'])
  })

  it('knows who is signing in and which mods were stopped', () => {
    const { manage } = stores([mod, modOf({ id: 'b', over: { haltNews: true } })])
    manage.signIn(mod.manifest.id)
    expect(manage.signingIn?.manifest.id).toBe(mod.manifest.id)
    manage.stopSigningIn()
    expect(manage.signingIn).toBeNull()
    expect(manage.halted.map(({ manifest }) => manifest.id)).toEqual(['b'])
  })
})
