import { createPinia, disposePinia, setActivePinia, type Pinia } from 'pinia'
import { reactive } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { normalizeKaraokeSettings, type KaraokeStatus } from '@/modules/neural/karaoke'
import { flushPromises } from '../../__tests__/storeTestUtils'
import { useKaraokeStore } from '../karaoke'

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }))
const settings = reactive({ karaoke: normalizeKaraokeSettings(null) })
vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke, Channel: class {} }))
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn() }))
vi.mock('@/stores/settings', () => ({ useSettingsStore: () => settings }))

let backend: KaraokeStatus
let pinia: Pinia
const calls = (command: string) => mocks.invoke.mock.calls.filter(([name]) => name === command).map(([, args]) => args)

describe('karaoke store', () => {
  beforeEach(() => {
    vi.useFakeTimers()
    pinia = createPinia()
    setActivePinia(pinia)
    settings.karaoke = normalizeKaraokeSettings(null)
    backend = { phase: 'off', blocked: null, tier: null, lighter: false, threads: null, speed: null, bufferedSeconds: 0, memoryMb: null }
    mocks.invoke.mockReset()
    mocks.invoke.mockImplementation(async (command: string) => {
      switch (command) {
        case 'get_neural_support': return {
          available: true, models: [{ package: 'vocalStandard', installed: true, downloading: false, sizeBytes: 1, storedBytes: 1, memoryMb: 115 }],
        }
        case 'configure_karaoke': return { ...backend, phase: 'preparing' }
        case 'get_karaoke_status': return backend
        default: return undefined
      }
    })
  })
  afterEach(() => {
    // 设置是共用的，上一个用例的 store 不能接着响应
    disposePinia(pinia)
    vi.useRealTimers()
  })

  it('looks whether the feature still works after a model could not be loaded', async () => {
    const store = useKaraokeStore()
    await flushPromises()
    store.setEnabled(true)
    await flushPromises()
    expect(calls('get_neural_support')).toHaveLength(1)
    backend = { ...backend, phase: 'blocked', blocked: 'loadFailed' }
    const release = store.watchStatus()
    await vi.advanceTimersByTimeAsync(3_000)
    release()
    expect(calls('get_neural_support')).toHaveLength(2)
  })

  it('stays off at start and sends the levels before turning on', async () => {
    const store = useKaraokeStore()
    await flushPromises()
    expect(store.enabled).toBe(false)
    expect(calls('configure_karaoke')).toEqual([])

    settings.karaoke = normalizeKaraokeSettings({ vocalLevel: 0.3 })
    await flushPromises()
    expect(calls('set_karaoke_levels')).toEqual([])
    store.setEnabled(true)
    await flushPromises()
    const order = mocks.invoke.mock.calls.map(([name]) => name).filter(name => /levels|configure/.test(name))
    expect(order).toEqual(['set_karaoke_levels', 'configure_karaoke'])
    expect(calls('set_karaoke_levels')).toEqual([{ vocals: 0.3, accompaniment: 1 }])
    expect(calls('configure_karaoke')).toEqual([{ options: { enabled: true, tier: 'ultra', mode: 'auto' } }])
    expect(store.status?.phase).toBe('preparing')
  })

  it('stops separating at the original mix and starts again when a level moves', async () => {
    const store = useKaraokeStore()
    await flushPromises()
    store.setEnabled(true)
    await flushPromises()
    store.applyPreset('original')
    await flushPromises()
    expect(store.enabled).toBe(true)
    expect(calls('configure_karaoke').at(-1)).toMatchObject({ options: { enabled: false } })
    store.applyPreset('accompaniment')
    await flushPromises()
    expect(calls('configure_karaoke').at(-1)).toMatchObject({ options: { enabled: true } })
    expect(store.preset).toBe('accompaniment')
  })

  it('sends only the newest level while a request is in flight', async () => {
    const store = useKaraokeStore()
    await flushPromises()
    store.setEnabled(true)
    await flushPromises()
    const answer = mocks.invoke.getMockImplementation()!
    let release = () => {}
    mocks.invoke.mockImplementation((command: string, ...rest: unknown[]) => command === 'set_karaoke_levels'
      ? new Promise<void>(resolve => { release = resolve })
      : answer(command, ...rest))
    for (const vocalLevel of [0.1, 0.2, 0.3, 0.4]) {
      store.update({ vocalLevel })
      await flushPromises()
    }
    expect(calls('set_karaoke_levels').slice(1)).toEqual([{ vocals: 0.1, accompaniment: 1 }])
    release()
    await flushPromises()
    expect(calls('set_karaoke_levels').slice(1)).toEqual([{ vocals: 0.1, accompaniment: 1 }, { vocals: 0.4, accompaniment: 1 }])
    release()
  })

  it('switching quickly ends with the last choice even when the backend is slow', async () => {
    const store = useKaraokeStore()
    await flushPromises()
    const answers: (() => void)[] = []
    mocks.invoke.mockImplementation((command: string) => command === 'configure_karaoke'
      ? new Promise((resolve, reject) => {
        answers.push(() => answers.length === 1 ? reject(new Error('busy')) : resolve({ ...backend, phase: 'off' }))
      })
      : Promise.resolve(undefined))
    for (const on of [true, false, true, false]) {
      store.setEnabled(on)
      await flushPromises()
    }
    expect(calls('configure_karaoke')).toHaveLength(1)
    answers[0]()
    await flushPromises()
    answers[1]()
    await flushPromises()
    expect(calls('configure_karaoke').map(({ options }) => options.enabled)).toEqual([true, false])
    expect(store.status?.phase).toBe('off')
  })

  it('shows as on again after the page is rebuilt, unless the user was faster', async () => {
    backend = { ...backend, phase: 'active' }
    const store = useKaraokeStore()
    await flushPromises()
    expect(store.enabled).toBe(true)

    disposePinia(pinia)
    pinia = createPinia()
    setActivePinia(pinia)
    const other = useKaraokeStore()
    other.setEnabled(false)
    await flushPromises()
    expect(other.enabled).toBe(false)
  })

  it('polls the status only while a panel is open and separation runs', async () => {
    const store = useKaraokeStore()
    await flushPromises()
    const initial = calls('get_karaoke_status').length
    const release = store.watchStatus()
    await vi.advanceTimersByTimeAsync(3_000)
    expect(calls('get_karaoke_status')).toHaveLength(initial)

    backend = { ...backend, phase: 'active', speed: 40 }
    store.setEnabled(true)
    await vi.advanceTimersByTimeAsync(2_000)
    expect(calls('get_karaoke_status').length).toBeGreaterThan(initial)
    expect(store.status?.speed).toBe(40)

    release()
    release()
    await flushPromises()
    const stopped = calls('get_karaoke_status').length
    await vi.advanceTimersByTimeAsync(5_000)
    expect(calls('get_karaoke_status')).toHaveLength(stopped)
  })
})
