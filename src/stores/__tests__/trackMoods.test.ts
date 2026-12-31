import { createPinia, setActivePinia } from 'pinia'
import { reactive } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { TrackInfo } from '@/types/track'
import { flushPromises } from './storeTestUtils'
import { useTrackMoodsStore } from '../trackMoods'

const mocks = vi.hoisted(() => ({ invoke: vi.fn(), listeners: new Map<string, () => void>() }))
const settings = reactive({ trackMoodEnabled: true, trackInsightSource: 'netease' })

vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke }))
vi.mock('@tauri-apps/api/event', () => ({
  listen: async (event: string, handler: () => void) => {
    mocks.listeners.set(event, handler)
    return () => mocks.listeners.delete(event)
  },
}))
vi.mock('@/stores/settings', () => ({ useSettingsStore: () => settings }))

const happy = { moods: [{ mood: 'happy', weight: 1 }], tags: [], bpm: null, source: 'netease', supplement: null }
const track = { id: '1', title: 't', artist: 'a', album: '', durationMs: 1, coverUrl: '', audioUrl: '', source: 'netease' } as TrackInfo

function calls(command: string) {
  return mocks.invoke.mock.calls.filter(([name]) => name === command)
}

describe('track moods store', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    Object.assign(settings, { trackMoodEnabled: true, trackInsightSource: 'netease' })
    mocks.invoke.mockReset()
    mocks.invoke.mockImplementation(async (command: string) => {
      switch (command) {
        case 'get_track_moods': return { a: happy }
        case 'backfill_track_moods': return { asked: 1, updated: 1, remaining: 0, failedKeys: [] }
        default: return true
      }
    })
  })

  it('loads the shown songs, backfills once per visit and reads the new results', async () => {
    const store = useTrackMoodsStore()
    store.show([])
    await flushPromises()
    expect(mocks.invoke).not.toHaveBeenCalled()

    store.show(['a', 'b'])
    await flushPromises()
    expect(store.moods).toEqual({ a: happy })
    expect(calls('backfill_track_moods')).toHaveLength(1)
    expect(calls('get_track_moods')).toHaveLength(2)

    // 听歌时统计会刷新，不跟着再补一轮
    store.show(['a', 'b', 'c'])
    await flushPromises()
    expect(calls('backfill_track_moods')).toHaveLength(1)

    // 只是名次变了：情绪还是那些，不重新读
    const reads = calls('get_track_moods').length
    store.show(['c', 'a', 'b'])
    await flushPromises()
    expect(calls('get_track_moods')).toHaveLength(reads)

    store.hide()
    await flushPromises()
    store.show(['a'])
    await flushPromises()
    expect(calls('backfill_track_moods')).toHaveLength(2)
  })

  it('reads the moods again when a sync brings new ones for the same songs', async () => {
    settings.trackInsightSource = 'local'
    const store = useTrackMoodsStore()
    mocks.invoke.mockResolvedValue({})
    store.show(['a'])
    await flushPromises()
    expect(store.moods).toEqual({})

    mocks.invoke.mockResolvedValue({ a: happy })
    mocks.listeners.get('track-moods-changed')?.()
    await flushPromises()
    expect(store.moods).toEqual({ a: happy })
    store.hide()
  })

  it('stops the previous visit and waits for its last batch before starting over', async () => {
    const pending: Array<() => void> = []
    mocks.invoke.mockImplementation((command: string) => command === 'get_track_moods'
      ? Promise.resolve({})
      : new Promise(resolve => pending.push(() => resolve({ asked: 8, updated: 0, remaining: 50, failedKeys: ['a'] }))))
    const store = useTrackMoodsStore()
    store.show(['a', 'b'])
    await flushPromises()
    store.hide()
    await flushPromises()
    store.show(['a', 'b'])
    await flushPromises()
    expect(calls('backfill_track_moods')).toHaveLength(1)

    pending.shift()?.()
    await flushPromises()
    expect(calls('backfill_track_moods')).toHaveLength(2)
    // 上次失败的歌这次重新询问
    expect(calls('backfill_track_moods')[1][1]).toMatchObject({ identityKeys: ['a', 'b'] })
    expect(pending).toHaveLength(1)
  })

  it('never goes online for the local source and clears everything when turned off', async () => {
    settings.trackInsightSource = 'local'
    const store = useTrackMoodsStore()
    store.show(['a'])
    await store.recognize(track, 7, async () => ['歌词'])
    await flushPromises()
    expect(calls('backfill_track_moods')).toHaveLength(0)
    expect(calls('lookup_track_mood')).toHaveLength(0)
    expect(calls('analyze_track_mood')[0][1]).toMatchObject({ lyrics: ['歌词'], requestGeneration: 7, track: { id: '1' } })

    expect(calls('stop_mood_analysis')).toHaveLength(0)
    settings.trackMoodEnabled = false
    await flushPromises()
    expect(store.moods).toEqual({})
    // 前面几个用例留下的 store 也在监听同一份设置
    expect(calls('stop_mood_analysis').length).toBeGreaterThan(0)
  })

  it('keeps the platform answer when the audio cannot be analysed', async () => {
    const store = useTrackMoodsStore()
    store.show(['a'])
    await flushPromises()
    const loaded = calls('get_track_moods').length
    mocks.invoke.mockImplementation(async (command: string) => {
      if (command === 'analyze_track_mood') throw new Error('unsupported')
      return command === 'get_track_moods' ? { a: happy } : true
    })
    await store.recognize(track, 7, async () => [])
    expect(calls('get_track_moods')).toHaveLength(loaded + 1)
  })
})
