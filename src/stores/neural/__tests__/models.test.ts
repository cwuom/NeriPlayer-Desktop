import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { InstallOutcome, InstallProgress, ModelPackage } from '@/modules/neural/models'
import { flushPromises } from '../../__tests__/storeTestUtils'
import { useNeuralModelsStore } from '../models'

const mocks = vi.hoisted(() => ({ invoke: vi.fn(), open: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({
  invoke: mocks.invoke,
  Channel: class { constructor(public onmessage: (value: unknown) => void) {} },
}))
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: mocks.open }))

const installed = new Set<ModelPackage>()
const downloading = new Set<ModelPackage>()
const partial = new Set<ModelPackage>()
let finish: (outcome: InstallOutcome) => void
let report: (progress: InstallProgress) => void

const calls = (command: string) => mocks.invoke.mock.calls.filter(([name]) => name === command)

describe('neural models store', () => {
  beforeEach(() => {
    vi.useFakeTimers()
    setActivePinia(createPinia())
    installed.clear()
    downloading.clear()
    partial.clear()
    mocks.open.mockReset()
    mocks.invoke.mockReset()
    mocks.invoke.mockImplementation((command: string, args?: { onProgress: { onmessage: typeof report } }) => {
      if (command === 'get_neural_support') {
        return Promise.resolve({
          available: true,
          models: (['vocalStandard', 'vocalUltra', 'lyricAlignment'] as const).map(name => ({
            package: name, installed: installed.has(name), downloading: downloading.has(name), sizeBytes: 10, memoryMb: null,
            storedBytes: installed.has(name) ? 10 : partial.has(name) ? 4 : 0,
          })),
        })
      }
      if (command === 'install_neural_model') report = args!.onProgress.onmessage
      if (command === 'install_neural_model' || command === 'import_neural_models') {
        return new Promise(resolve => { finish = resolve })
      }
      return Promise.resolve()
    })
  })
  afterEach(() => { vi.useRealTimers() })

  it('follows a download to the end and ignores a second click', async () => {
    const store = useNeuralModelsStore()
    await flushPromises()
    const done = store.install('vocalStandard')
    expect(await store.install('vocalStandard')).toBe(false)
    expect(calls('install_neural_model')).toHaveLength(1)
    report({ doneBytes: 4, totalBytes: 10 })
    expect(store.installOf('vocalStandard')).toEqual({ phase: 'downloading', doneBytes: 4, totalBytes: 10 })
    expect(store.installOf('vocalUltra').phase).toBe('idle')

    installed.add('vocalStandard')
    finish({ status: 'installed' })
    expect(await done).toBe(true)
    expect(store.isInstalled('vocalStandard')).toBe(true)
    // 迟到的进度不能把它改回下载中
    report({ doneBytes: 10, totalBytes: 10 })
    expect(store.installOf('vocalStandard').phase).toBe('idle')
  })

  it('keeps a failure on screen, but a cancelled download is no failure', async () => {
    const store = useNeuralModelsStore()
    await flushPromises()
    let done = store.install('lyricAlignment')
    finish({ status: 'failed', reason: 'network' })
    expect(await done).toBe(false)
    expect(store.installOf('lyricAlignment')).toEqual({ phase: 'failed', reason: 'network' })

    done = store.install('lyricAlignment')
    store.cancel('lyricAlignment')
    expect(calls('cancel_neural_install')).toEqual([['cancel_neural_install', { package: 'lyricAlignment' }]])
    finish({ status: 'failed', reason: 'cancelled' })
    expect(await done).toBe(false)
    expect(store.installOf('lyricAlignment').phase).toBe('idle')
  })

  it('imports the picked files and does nothing when the picker is closed', async () => {
    const store = useNeuralModelsStore()
    await flushPromises()
    mocks.open.mockResolvedValueOnce(null)
    expect(await store.importFrom('lyricAlignment', 't')).toBe(false)
    expect(calls('import_neural_models')).toHaveLength(0)

    mocks.open.mockResolvedValueOnce(['/a.pte', '/b.bin'])
    const done = store.importFrom('lyricAlignment', 't')
    await flushPromises()
    expect(store.installOf('lyricAlignment').phase).toBe('importing')
    expect(calls('import_neural_models')[0][1]).toEqual({ paths: ['/a.pte', '/b.bin'] })
    finish({ status: 'failed', reason: 'unrecognized' })
    expect(await done).toBe(false)
    expect(store.installOf('lyricAlignment')).toEqual({ phase: 'failed', reason: 'unrecognized' })
  })

  it('says so when the picked files are only a part of the model', async () => {
    const store = useNeuralModelsStore()
    await flushPromises()
    mocks.open.mockResolvedValue(['/a.pte'])
    const part = store.importFrom('lyricAlignment', 't')
    await flushPromises()
    finish({ status: 'installed' })
    expect(await part).toBe(false)
    expect(store.installOf('lyricAlignment')).toEqual({ phase: 'failed', reason: 'unrecognized' })

    const rest = store.importFrom('lyricAlignment', 't')
    await flushPromises()
    installed.add('lyricAlignment')
    finish({ status: 'installed' })
    expect(await rest).toBe(true)
    expect(store.installOf('lyricAlignment').phase).toBe('idle')
  })

  it('is not content with another model when this one is still incomplete', async () => {
    const store = useNeuralModelsStore()
    await flushPromises()
    mocks.open.mockResolvedValue(['/vocals.pte', '/a.pte'])
    const mixed = store.importFrom('lyricAlignment', 't')
    await flushPromises()
    installed.add('vocalStandard')
    partial.add('lyricAlignment')
    finish({ status: 'installed' })
    expect(await mixed).toBe(false)
    expect(store.isInstalled('vocalStandard')).toBe(true)
    expect(store.installOf('lyricAlignment')).toEqual({ phase: 'failed', reason: 'unrecognized' })

    partial.clear()
    const other = store.importFrom('lyricAlignment', 't')
    await flushPromises()
    installed.add('vocalUltra')
    finish({ status: 'installed' })
    await other
    expect(store.installOf('lyricAlignment').phase).toBe('idle')
  })

  it('tells whether a model is really gone', async () => {
    installed.add('vocalUltra')
    const store = useNeuralModelsStore()
    await flushPromises()
    expect(await store.remove('vocalUltra')).toBe(false)
    installed.clear()
    expect(await store.remove('vocalUltra')).toBe(true)
    mocks.invoke.mockRejectedValueOnce(new Error('in use'))
    await store.remove('vocalUltra')
    expect(store.installOf('vocalUltra')).toEqual({ phase: 'failed', reason: 'storage' })
  })

  it('offers to delete what an unfinished download left behind', async () => {
    const store = useNeuralModelsStore()
    await flushPromises()
    expect(store.hasLeftovers('vocalStandard')).toBe(false)
    const done = store.install('vocalStandard')
    partial.add('vocalStandard')
    finish({ status: 'failed', reason: 'network' })
    await done
    expect(store.hasLeftovers('vocalStandard')).toBe(true)
    partial.clear()
    await store.remove('vocalStandard')
    expect(store.hasLeftovers('vocalStandard')).toBe(false)
    expect(store.installOf('vocalStandard').phase).toBe('idle')
    installed.add('vocalStandard')
    await store.refresh()
    expect(store.hasLeftovers('vocalStandard')).toBe(false)
  })

  it('waits for a download started before the page was rebuilt', async () => {
    downloading.add('vocalUltra')
    const store = useNeuralModelsStore()
    await flushPromises()
    expect(store.installOf('vocalUltra')).toEqual({ phase: 'downloading', doneBytes: 0, totalBytes: 0 })
    await vi.advanceTimersByTimeAsync(2_000)
    expect(calls('get_neural_support')).toHaveLength(2)

    downloading.clear()
    installed.add('vocalUltra')
    await vi.advanceTimersByTimeAsync(2_000)
    expect(store.installOf('vocalUltra').phase).toBe('idle')
    expect(store.isInstalled('vocalUltra')).toBe(true)
    await vi.advanceTimersByTimeAsync(10_000)
    expect(calls('get_neural_support')).toHaveLength(3)
  })
})
