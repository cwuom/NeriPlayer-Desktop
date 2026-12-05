import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { reactive, ref } from 'vue'
import { MemoryStorage } from '@/modules/__tests__/memoryStorage'
import { createHeartbeat, readPersistedHeartbeatState } from '@/stores/player/heartbeat'
import { useDislikedSongsStore } from '@/stores/dislikedSongs'
import { deferred, flushPromises } from '@/stores/__tests__/storeTestUtils'
import type { TrackInfo } from '@/types/track'

const mocks = vi.hoisted(() => ({
  invoke: null as null | ((command: string, args?: Record<string, unknown>) => Promise<unknown>),
  toasts: [] as string[],
  auth: null as null | { netease: { loggedIn: boolean } },
  room: null as null | { roomId: string | null },
}))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => mocks.invoke!(command, args),
}))
vi.mock('@/i18n', () => ({ default: { global: { t: (key: string) => key } } }))
vi.mock('@/utils/logger', () => ({
  createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }),
}))
vi.mock('@/stores/auth', () => ({ useAuthStore: () => mocks.auth }))
vi.mock('@/stores/listenTogether', () => ({ useListenTogetherStore: () => mocks.room }))
vi.mock('@/stores/toast', () => ({ useToastStore: () => ({ show: (text: string) => mocks.toasts.push(text) }) }))

function track(id: string): TrackInfo {
  return { id, title: id, artist: 'artist', album: '', durationMs: 1000, coverUrl: '', audioUrl: '' }
}

function song(id: number) {
  return { id, name: `song ${id}`, ar: [{ name: 'A' }], al: { name: 'B', picUrl: '' }, dt: 1000 }
}

const ids = (tracks: TrackInfo[]) => tracks.map(item => item.id)

function setup(queueIds = ['netease:1', 'netease:2', 'netease:3'], index = 0) {
  const queue = ref(queueIds.map(track))
  const queueIndex = ref(index)
  const ctx = {
    settings: reactive({ keepPlaybackMode: true }) as never,
    queue,
    queueIndex,
    currentTrack: ref<TrackInfo | null>(queue.value[index] ?? null),
    isPlaying: ref(false),
    shuffleEnabled: ref(false),
    savePlayerState: vi.fn(),
    maybePrefetchNext: vi.fn(),
  }
  return { ...ctx, ...createHeartbeat(ctx) }
}

let requests: Array<Record<string, unknown> | undefined>

beforeEach(() => {
  setActivePinia(createPinia())
  vi.stubGlobal('localStorage', new MemoryStorage())
  mocks.toasts = []
  mocks.auth = reactive({ netease: { loggedIn: true } })
  mocks.room = reactive({ roomId: null })
  requests = []
  mocks.invoke = async (_command, args) => {
    requests.push(args)
    return { status: 'ok', songs: [song(10), song(11)] }
  }
})

describe('createHeartbeat', () => {
  it('inserts recommendations right after the current song and restores the queue when turned off', async () => {
    const state = setup()
    expect(state.setHeartbeatEnabled(true)).toBe(true)
    await flushPromises()

    expect(requests[0]).toMatchObject({ seedSongId: 1, limit: 30 })
    expect(requests[0]?.excludeIds).toEqual([1, 2, 3])
    expect(ids(state.queue.value)).toEqual(['netease:1', 'netease:10', 'netease:11', 'netease:2', 'netease:3'])
    expect(state.isHeartbeatInserted(track('netease:10'))).toBe(true)
    expect(readPersistedHeartbeatState(localStorage.getItem('neri:heartbeat-state'))).toEqual({
      enabled: true, insertedKeys: ['netease:10', 'netease:11'],
    })

    // 播到心动歌上再关：正在播的那首保留，其余心动歌删掉
    state.queueIndex.value = 1
    state.currentTrack.value = state.queue.value[1]
    state.setHeartbeatEnabled(false)
    await flushPromises()
    expect(ids(state.queue.value)).toEqual(['netease:1', 'netease:10', 'netease:2', 'netease:3'])
    expect(state.queueIndex.value).toBe(1)
    expect(state.heartbeatEnabled.value).toBe(false)
  })

  it('drops a batch that arrives after the user switched songs and checks again for the new song', async () => {
    const state = setup()
    const first = deferred<unknown>()
    mocks.invoke = async (_command, args) => {
      requests.push(args)
      return requests.length === 1 ? first.promise : { status: 'ok', songs: [song(20)] }
    }
    state.setHeartbeatEnabled(true)
    await flushPromises()
    state.queueIndex.value = 1
    state.currentTrack.value = state.queue.value[1]
    await flushPromises()
    first.resolve({ status: 'ok', songs: [song(10)] })
    await flushPromises()

    expect(requests.map(args => args?.seedSongId)).toEqual([1, 2])
    expect(ids(state.queue.value)).toEqual(['netease:1', 'netease:2', 'netease:20', 'netease:3'])
  })

  it('skips disliked songs and tells the user when nothing could be found on enable', async () => {
    useDislikedSongsStore().toggle(track('netease:10'))
    useDislikedSongsStore().toggle(track('netease:11'))
    const state = setup()
    state.setHeartbeatEnabled(true)
    await flushPromises()

    expect(requests[0]?.excludeIds).toEqual([1, 2, 3, 10, 11])
    expect(ids(state.queue.value)).toEqual(['netease:1', 'netease:2', 'netease:3'])
    expect(mocks.toasts).toEqual(['player.heartbeat_candidates_insufficient'])
    expect(state.heartbeatEnabled.value).toBe(true)
  })

  it('stops requesting after repeated refill failures and only says so once', async () => {
    mocks.invoke = async (_command, args) => {
      requests.push(args)
      return { status: 'failed', songs: [] }
    }
    const state = setup(['netease:1', 'netease:2', 'netease:3', 'netease:4', 'netease:5'])
    state.setHeartbeatEnabled(true)
    await flushPromises()
    for (const index of [1, 2, 3, 4]) {
      state.queueIndex.value = index
      state.currentTrack.value = state.queue.value[index]
      await flushPromises()
    }
    // enable 立刻提示一次；之后第三次连续失败触发熔断，不再请求
    expect(requests).toHaveLength(3)
    expect(mocks.toasts).toEqual(['player.heartbeat_candidates_insufficient'])
  })

  it('refuses to start inside a Listen Together room and turns off when a room is joined', async () => {
    const state = setup()
    mocks.room!.roomId = 'room'
    expect(state.setHeartbeatEnabled(true)).toBe(false)
    expect(mocks.toasts).toEqual(['player.heartbeat_room_cannot_enable'])

    mocks.room!.roomId = null
    state.setHeartbeatEnabled(true)
    await flushPromises()
    const queued = ids(state.queue.value)
    mocks.room!.roomId = 'room'
    await flushPromises()
    expect(state.heartbeatEnabled.value).toBe(false)
    // 房间接管队列，本地不还原
    expect(ids(state.queue.value)).toEqual(queued)
    expect(mocks.toasts.at(-1)).toBe('player.heartbeat_room_auto_disabled')
  })

  it('is unavailable without a NetEase login or for other sources', () => {
    const state = setup(['bilibili:BV1', 'netease:2'])
    expect(state.heartbeatAvailable.value).toBe(false)
    expect(state.setHeartbeatEnabled(true)).toBe(false)
    state.currentTrack.value = state.queue.value[1]
    expect(state.heartbeatAvailable.value).toBe(true)
    mocks.auth!.netease.loggedIn = false
    expect(state.heartbeatAvailable.value).toBe(false)
  })

  it('restores the switch and the inserted songs still in the queue without fetching', async () => {
    localStorage.setItem('neri:heartbeat-state', JSON.stringify({
      enabled: true, insertedKeys: ['netease:2', 'netease:gone'],
    }))
    const state = setup()
    state.restoreHeartbeatState()
    await flushPromises()
    expect(state.heartbeatEnabled.value).toBe(true)
    expect(state.isHeartbeatInserted(track('netease:2'))).toBe(true)
    expect(requests).toHaveLength(0)

    state.releaseHeartbeatOwnership(track('netease:2'))
    state.setHeartbeatEnabled(false)
    expect(ids(state.queue.value)).toEqual(['netease:1', 'netease:2', 'netease:3'])
  })
})
