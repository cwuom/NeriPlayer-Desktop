import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { computed, reactive, ref } from 'vue'
import { MemoryStorage } from '@/modules/__tests__/memoryStorage'
import { createHeartbeat, readPersistedHeartbeatState, type HeartbeatContext } from '@/stores/player/heartbeat'
import type { DislikeEntry } from '@/modules/netease/dislikedArtists'
import { useDislikesStore } from '@/stores/heartbeat/dislikes'
import { deferred, flushPromises } from '@/stores/__tests__/storeTestUtils'
import type { TrackInfo } from '@/types/track'
import { hasPageWork } from '@/modules/persistence/pageWork'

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

function songBy(id: number, ...artists: Array<[number, string]>) {
  return { ...song(id), ar: artists.map(([artistId, name]) => ({ id: artistId, name })) }
}

function artistEntry(key: string, overrides: Partial<DislikeEntry> = {}): DislikeEntry {
  return {
    key, kind: 'ARTIST', permanent: true, suppressCount: null, suppressUsed: 0, blockUntilMs: null,
    createdAtMs: 1, updatedAtMs: 1, title: null, subtitle: null, ...overrides,
  }
}

const songEntry = (key: string, overrides: Partial<DislikeEntry> = {}) => artistEntry(key, { kind: 'SONG', ...overrides })

function setup(queueIds = ['netease:1', 'netease:2', 'netease:3'], index = 0) {
  const queue = ref(queueIds.map(track))
  const queueIndex = ref(index)
  const ctx = {
    settings: reactive({ keepPlaybackMode: true }) as unknown as HeartbeatContext['settings'],
    queue,
    queueIndex,
    currentTrack: ref<TrackInfo | null>(queue.value[index] ?? null),
    isPlaying: ref(false),
    shuffleEnabled: ref(false),
    savePlayerState: vi.fn(),
    maybePrefetchNext: vi.fn(),
    dislikeRevision: computed(() => ({ rules: useDislikesStore().rules, expirations: 0 })),
    queueSkips: () => (skipped: number) => skippedIds.has(queue.value[skipped].id),
  }
  return { ...ctx, ...createHeartbeat(ctx) }
}

/** 切歌时会跳过的歌 */
let skippedIds: Set<string>
let requests: Array<Record<string, unknown> | undefined>

beforeEach(() => {
  setActivePinia(createPinia())
  vi.stubGlobal('localStorage', new MemoryStorage())
  mocks.toasts = []
  mocks.auth = reactive({ netease: { loggedIn: true } })
  mocks.room = reactive({ roomId: null })
  requests = []
  skippedIds = new Set()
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

  it('keeps the page during automatic refills that show no search indicator', async () => {
    const state = setup()
    state.restoreHeartbeatState({ enabled: true, insertedKeys: [] })
    const batch = deferred<unknown>()
    mocks.invoke = async () => batch.promise
    state.isPlaying.value = true
    await flushPromises()
    expect(state.heartbeatSearching.value).toBe(false)
    expect(hasPageWork()).toBe(true)
    batch.resolve({ status: 'ok', songs: [song(10)] })
    await flushPromises()
    expect(hasPageWork()).toBe(false)
    expect(ids(state.queue.value)).toContain('netease:10')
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

  it('drops a batch that arrives after signing out', async () => {
    const state = setup()
    const batch = deferred<unknown>()
    mocks.invoke = async () => batch.promise
    state.setHeartbeatEnabled(true)
    await flushPromises()
    mocks.auth!.netease.loggedIn = false
    batch.resolve({ status: 'ok', songs: [song(10)] })
    await flushPromises()
    expect(ids(state.queue.value)).not.toContain('netease:10')
  })

  it('skips disliked songs and tells the user when nothing could be found on enable', async () => {
    useDislikesStore().entries = [songEntry('netease:10'), songEntry('netease:11')]
    const state = setup()
    state.setHeartbeatEnabled(true)
    await flushPromises()

    expect(requests[0]?.excludeIds).toEqual([1, 2, 3, 10, 11])
    expect(ids(state.queue.value)).toEqual(['netease:1', 'netease:2', 'netease:3'])
    expect(mocks.toasts).toEqual(['player.heartbeat_candidates_insufficient'])
    expect(state.heartbeatEnabled.value).toBe(true)
  })

  it('skips songs of disliked artists but leaves recommendations already in the queue', async () => {
    const state = setup()
    state.setHeartbeatEnabled(true)
    await flushPromises()
    expect(ids(state.queue.value)).toContain('netease:10')

    // 与 Android 一样，标记之后不清理已经排进队列的推荐歌
    useDislikesStore().entries = [artistEntry('netease-artist:7'), artistEntry('artist:a'), artistEntry('artist:nameless')]
    await flushPromises()
    expect(ids(state.queue.value)).toContain('netease:10')

    mocks.invoke = async (_command, args) => {
      requests.push(args)
      return { status: 'ok', songs: [songBy(20, [7, 'Seven']), songBy(21, [7, 'Seven'], [8, 'Eight']), song(22), songBy(23, [9, 'Nine']), songBy(24, [9, 'Nine'], [0, 'Nameless'])] }
    }
    state.queueIndex.value = 2
    state.currentTrack.value = state.queue.value[2]
    await flushPromises()
    const queued = ids(state.queue.value)
    expect(queued).toContain('netease:23')
    for (const id of ['netease:20', 'netease:21', 'netease:22', 'netease:24']) expect(queued).not.toContain(id)
  })

  it('counts skips only for batches that were used and announces a released artist once', async () => {
    const counted = artistEntry('netease-artist:7', { permanent: false, suppressCount: 2, suppressUsed: 1 })
    const spent = artistEntry('netease-artist:8', { permanent: false, suppressCount: 3, suppressUsed: 3, title: 'Eight' })
    useDislikesStore().entries = [counted, spent]
    const songs = [songBy(20, [7, 'Seven']), songBy(21, [8, 'Eight']), songBy(22, [8, 'Eight'])]
    const first = deferred<unknown>()
    const outcomes: unknown[] = []
    mocks.invoke = async (command, args) => {
      if (command === 'record_dislike_outcome') {
        outcomes.push(args)
        return { entries: [], released: args!.released }
      }
      requests.push(args)
      return requests.length === 1 ? first.promise : { status: 'ok', songs }
    }
    const state = setup()
    state.setHeartbeatEnabled(true)
    await flushPromises()
    // 切歌后才返回的批次被丢弃，不算跳过
    state.queueIndex.value = 1
    state.currentTrack.value = state.queue.value[1]
    first.resolve({ status: 'ok', songs })
    await flushPromises()

    expect(requests).toHaveLength(2)
    expect(outcomes).toEqual([{ rejected: [counted], released: [spent] }])
    expect(mocks.toasts).toEqual(['player.heartbeat_dislike_artist_released'])
    expect(ids(state.queue.value)).toEqual(['netease:1', 'netease:2', 'netease:21', 'netease:22', 'netease:3'])
  })

  it('follows the skip limits set on the phone for single songs', async () => {
    const counted = songEntry('netease:10', { permanent: false, suppressCount: 2, suppressUsed: 1 })
    const spent = songEntry('netease:11', { permanent: false, suppressCount: 3, suppressUsed: 3 })
    const expired = songEntry('netease:12', { permanent: false, blockUntilMs: 1 })
    useDislikesStore().entries = [counted, spent, expired]
    const outcomes: unknown[] = []
    mocks.invoke = async (command, args) => {
      if (command === 'record_dislike_outcome') {
        outcomes.push(args)
        return { entries: [], released: args!.released }
      }
      requests.push(args)
      return { status: 'ok', songs: [song(10), song(11), song(12)] }
    }
    const state = setup()
    state.setHeartbeatEnabled(true)
    await flushPromises()

    // 按次数屏蔽的歌要取回来才能计次
    expect(requests[0]?.excludeIds).toEqual([1, 2, 3])
    expect(ids(state.queue.value)).toEqual(['netease:1', 'netease:11', 'netease:12', 'netease:2', 'netease:3'])
    expect(outcomes).toEqual([{ rejected: [counted], released: [spent] }])
    expect(mocks.toasts).toEqual(['player.heartbeat_dislike_song_released'])
  })

  it('keeps asking when every recommendation was blocked by artist, since the service still works', async () => {
    useDislikesStore().entries = [artistEntry('artist:a')]
    const state = setup(['netease:1', 'netease:2', 'netease:3', 'netease:4', 'netease:5'])
    state.setHeartbeatEnabled(true)
    await flushPromises()
    for (const index of [1, 2, 3, 4]) {
      state.queueIndex.value = index
      state.currentTrack.value = state.queue.value[index]
      await flushPromises()
    }
    expect(requests).toHaveLength(5)
    expect(mocks.toasts).toEqual(['player.heartbeat_candidates_insufficient'])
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

    state.releaseHeartbeatOwnership([track('netease:2')])
    state.setHeartbeatEnabled(false)
    expect(ids(state.queue.value)).toEqual(['netease:1', 'netease:2', 'netease:3'])
  })

  it('takes the session back from the tray even when the play mode is not remembered', async () => {
    const state = setup()
    state.settings.keepPlaybackMode = false
    state.restoreHeartbeatState({ enabled: true, insertedKeys: ['netease:3', 'netease:gone'] })
    await flushPromises()
    expect(state.heartbeatEnabled.value).toBe(true)
    expect(state.heartbeatSession()).toEqual({ enabled: true, insertedKeys: ['netease:3'], pinnedNextKeys: [] })
    expect(requests).toHaveLength(0)
  })

  it('refills as soon as the login state arrives after a rebuild, but only while playing', async () => {
    mocks.auth!.netease.loggedIn = false
    const state = setup()
    state.restoreHeartbeatState({ enabled: true, insertedKeys: [] })
    state.isPlaying.value = true
    state.queueIndex.value = 1
    state.currentTrack.value = state.queue.value[1]
    await flushPromises()
    expect(requests).toHaveLength(0)
    mocks.auth!.netease.loggedIn = true
    await flushPromises()
    expect(requests.map(args => args?.seedSongId)).toEqual([2])
    expect(ids(state.queue.value)).toEqual(['netease:1', 'netease:2', 'netease:10', 'netease:11', 'netease:3'])

    requests = []
    mocks.auth!.netease.loggedIn = false
    const paused = setup()
    paused.restoreHeartbeatState({ enabled: true, insertedKeys: [] })
    state.isPlaying.value = false
    await flushPromises()
    mocks.auth!.netease.loggedIn = true
    await flushPromises()
    expect(requests).toHaveLength(0)
  })

  it('keeps a Play Next pick ahead of new recommendations after the page was rebuilt', async () => {
    const before = setup(['netease:1', 'netease:9', 'netease:2'])
    before.restoreHeartbeatState({ enabled: true, insertedKeys: [] })
    before.releaseHeartbeatOwnership([track('netease:9')], { playNext: true })
    before.releaseHeartbeatOwnership([track('netease:gone')], { playNext: true })
    const session = before.heartbeatSession()
    expect(session.pinnedNextKeys).toEqual(['netease:9', 'netease:gone'])

    const after = setup(['netease:1', 'netease:9', 'netease:2'])
    after.restoreHeartbeatState(session)
    expect(after.heartbeatSession().pinnedNextKeys).toEqual(['netease:9'])
    after.isPlaying.value = true
    await flushPromises()
    expect(ids(after.queue.value)).toEqual(['netease:1', 'netease:9', 'netease:10', 'netease:11', 'netease:2'])
  })

  it('keeps a Play Next pick ahead of a batch that was already in flight', async () => {
    const state = setup()
    const pending = deferred<unknown>()
    mocks.invoke = async (_command, args) => {
      requests.push(args)
      return pending.promise
    }
    state.setHeartbeatEnabled(true)
    await flushPromises()
    // 请求还没回来时用户点了「下一首播放」
    const next = track('netease:9')
    state.releaseHeartbeatOwnership([next], { playNext: true })
    state.queue.value = [state.queue.value[0], next, ...state.queue.value.slice(1)]
    pending.resolve({ status: 'ok', songs: [song(10)] })
    await flushPromises()
    expect(ids(state.queue.value)).toEqual(['netease:1', 'netease:9', 'netease:10', 'netease:2', 'netease:3'])
  })

  it('drops a batch when the user switches away and back to the same song mid-request', async () => {
    const state = setup()
    const first = deferred<unknown>()
    mocks.invoke = async (_command, args) => {
      requests.push(args)
      return requests.length === 1 ? first.promise : { status: 'ok', songs: [song(30)] }
    }
    state.setHeartbeatEnabled(true)
    await flushPromises()
    state.currentTrack.value = state.queue.value[1]
    await flushPromises()
    state.currentTrack.value = state.queue.value[0]
    await flushPromises()
    first.resolve({ status: 'ok', songs: [song(10)] })
    await flushPromises()
    expect(ids(state.queue.value)).toEqual(['netease:1', 'netease:30', 'netease:2', 'netease:3'])
  })

  it('refills when recommendations still ahead will be skipped after all', async () => {
    const state = setup()
    mocks.invoke = async () => ({ status: 'ok', songs: [song(10), song(11), song(12), song(13), song(14)] })
    state.setHeartbeatEnabled(true)
    await flushPromises()
    mocks.invoke = async () => ({ status: 'ok', songs: [song(20)] })
    state.isPlaying.value = true
    await flushPromises()
    expect(ids(state.queue.value)).not.toContain('netease:20')
    skippedIds = new Set(['netease:13', 'netease:14'])
    useDislikesStore().entries = [songEntry('netease:13'), songEntry('netease:14')]
    await flushPromises()
    expect(ids(state.queue.value)).toContain('netease:20')
  })

  it('refills after a mark that blocked every recommendation is taken back', async () => {
    const state = setup(['netease:1'])
    useDislikesStore().entries = [songEntry('netease:20')]
    mocks.invoke = async () => ({ status: 'ok', songs: [song(20)] })
    state.setHeartbeatEnabled(true)
    state.isPlaying.value = true
    await flushPromises()
    expect(ids(state.queue.value)).toEqual(['netease:1'])
    useDislikesStore().entries = []
    await flushPromises()
    expect(ids(state.queue.value)).toEqual(['netease:1', 'netease:20'])
  })

  it('refills when a timed mark runs out during a song', async () => {
    const state = setup(['netease:1'])
    vi.useFakeTimers()
    try {
      useDislikesStore().entries = [songEntry('netease:20', { permanent: false, blockUntilMs: Date.now() + 5_000 })]
      mocks.invoke = async () => ({ status: 'ok', songs: [song(20)] })
      state.setHeartbeatEnabled(true)
      state.isPlaying.value = true
      await vi.advanceTimersByTimeAsync(4_000)
      expect(ids(state.queue.value)).toEqual(['netease:1'])
      await vi.advanceTimersByTimeAsync(2_000)
      expect(ids(state.queue.value)).toEqual(['netease:1', 'netease:20'])
    } finally {
      vi.useRealTimers()
    }
  })

  it('refills when playback starts skipping disliked songs', async () => {
    const state = setup()
    mocks.invoke = async () => ({ status: 'ok', songs: [song(10), song(11), song(12), song(13), song(14)] })
    state.setHeartbeatEnabled(true)
    await flushPromises()
    mocks.invoke = async () => ({ status: 'ok', songs: [song(20)] })
    state.isPlaying.value = true
    await flushPromises()
    expect(ids(state.queue.value)).not.toContain('netease:20')
    skippedIds = new Set(['netease:13', 'netease:14'])
    state.settings.dislikeListInPlaybackEnabled = true
    await flushPromises()
    expect(ids(state.queue.value)).toContain('netease:20')
  })

  it('asks again when the mark was taken back while an empty answer was on its way', async () => {
    const state = setup(['netease:1'])
    useDislikesStore().entries = [songEntry('netease:20')]
    const first = deferred<unknown>()
    let asked = 0
    mocks.invoke = async () => (++asked === 1 ? first.promise : { status: 'ok', songs: [song(20)] })
    state.isPlaying.value = true
    state.setHeartbeatEnabled(true)
    await flushPromises()
    useDislikesStore().entries = []
    await flushPromises()
    first.resolve({ status: 'ok', songs: [] })
    await flushPromises()
    expect(ids(state.queue.value)).toEqual(['netease:1', 'netease:20'])
    expect(asked).toBe(2)
  })

  it('does not use up other marks because its own count of one ran out', async () => {
    const state = setup(['netease:1'])
    const entries = (used: number) => [
      songEntry('netease:20', { permanent: false, suppressCount: 1, suppressUsed: Math.min(used, 1) }),
      songEntry('netease:21', { permanent: false, suppressCount: 2, suppressUsed: Math.min(used, 2) }),
    ]
    let fills = 0
    mocks.invoke = async (command) => {
      if (command === 'record_dislike_outcome') return { entries: entries(fills), released: [] }
      fills++
      return { status: 'ok', songs: [song(20), song(21)] }
    }
    useDislikesStore().entries = entries(0)
    await flushPromises()
    state.isPlaying.value = true
    state.setHeartbeatEnabled(true)
    for (let round = 0; round < 10; round++) await flushPromises()
    expect(fills).toBe(1)
  })

  it('does not ask again just because skipping its own recommendations was counted', async () => {
    const state = setup(['netease:1'])
    state.setHeartbeatEnabled(true)
    await flushPromises()
    const counted = (suppressUsed: number) => songEntry('netease:20', { permanent: false, suppressCount: 50, suppressUsed })
    let fills = 0
    mocks.invoke = async (command) => {
      if (command === 'record_dislike_outcome') return { entries: [counted(fills)], released: [] }
      fills++
      return { status: 'ok', songs: [song(20)] }
    }
    useDislikesStore().entries = [counted(0)]
    state.isPlaying.value = true
    for (let round = 0; round < 20; round++) await flushPromises()
    expect(fills).toBeGreaterThan(0)
    expect(fills).toBeLessThanOrEqual(2)
    expect(ids(state.queue.value)).not.toContain('netease:20')
  })

  it('stops owning a recommendation the user removed from the queue', async () => {
    const state = setup()
    state.setHeartbeatEnabled(true)
    await flushPromises()
    const removed = state.queue.value[1]
    state.forgetHeartbeatTrack(removed)
    expect(state.isHeartbeatInserted(removed)).toBe(false)
    // 之后从别处再加回来并关掉心动，这首不会被当成推荐删掉
    state.setHeartbeatEnabled(false)
    expect(ids(state.queue.value)).toEqual(['netease:1', 'netease:10', 'netease:2', 'netease:3'])
  })

  it('saves the heartbeat snapshot as soon as remembering the play mode is turned on', async () => {
    const state = setup()
    state.settings.keepPlaybackMode = false
    expect(state.setHeartbeatEnabled(true)).toBe(true)
    expect(state.setHeartbeatEnabled(true)).toBe(true)
    await flushPromises()
    expect(localStorage.getItem('neri:heartbeat-state')).toBeNull()
    state.settings.keepPlaybackMode = true
    await flushPromises()
    expect(readPersistedHeartbeatState(localStorage.getItem('neri:heartbeat-state'))).toEqual({
      enabled: true, insertedKeys: ['netease:10', 'netease:11'],
    })
  })
})

describe('readPersistedHeartbeatState', () => {
  it('rejects missing, corrupt or malformed snapshots and drops bad keys', () => {
    expect(readPersistedHeartbeatState(null)).toBeNull()
    expect(readPersistedHeartbeatState('{oops')).toBeNull()
    expect(readPersistedHeartbeatState('null')).toBeNull()
    expect(readPersistedHeartbeatState('{"insertedKeys":[]}')).toBeNull()
    expect(readPersistedHeartbeatState('{"enabled":true,"insertedKeys":"x"}')).toEqual({ enabled: true, insertedKeys: [] })
    expect(readPersistedHeartbeatState('{"enabled":false,"insertedKeys":["a",1,""]}'))
      .toEqual({ enabled: false, insertedKeys: ['a'] })
  })
})
